use super::*;

pub(super) fn meta_row_label(label: &str) -> Span<'static> {
    Span::styled(
        format!("{label:<9} "),
        Style::default().fg(crate::ui::theme::dark_gray()),
    )
}

pub(super) fn meta_value_fg() -> Color {
    crate::ui::theme::text_body()
}

pub(super) fn description_reaction_lines(
    reactions: &HashMap<String, u64>,
    card_bar: &Span<'static>,
    after_content: bool,
) -> Vec<Line<'static>> {
    let Some(spans) = super::helpers::reaction_summary_spans(reactions) else {
        return Vec::new();
    };
    let mut line = vec![card_bar.clone()];
    line.extend(spans);
    if after_content {
        vec![Line::from(card_bar.clone()), Line::from(line)]
    } else {
        vec![Line::from(line)]
    }
}

pub(super) fn ci_summary_label(pr: &crate::types::PullRequest) -> &'static str {
    use crate::types::ChecksState;

    match pr.checks_state {
        ChecksState::Success => "All checks passed",
        ChecksState::Failure => "Some checks failed",
        ChecksState::Pending if pr.has_only_pending_checks() => "Checks pending",
        ChecksState::Pending => "Checks in progress",
        ChecksState::Unknown => "Checks",
    }
}

pub(super) fn ci_run_duration_label(run: &crate::types::CheckRun) -> String {
    match (&run.started_at, &run.completed_at) {
        (Some(s), Some(c)) => super::helpers::format_duration(s, c),
        _ if run.is_running() => "(running)".to_string(),
        _ if run.state == crate::types::ChecksState::Pending => {
            let label = match run.status.as_str() {
                "QUEUED" => "queued",
                "WAITING" => "waiting",
                "REQUESTED" => "requested",
                "EXPECTED" => "expected",
                _ => "pending",
            };
            format!("({label})")
        }
        _ => String::new(),
    }
}

pub(super) fn conversation_status_spans(
    pr: &crate::types::PullRequest,
    loading_spinner: Option<&str>,
) -> Vec<Span<'static>> {
    use crate::types::{ChecksState, PullRequestReadiness, ReadinessItemKind, ReadinessTone};

    let summary = PullRequestReadiness::from_pull_request(pr).overview_summary();
    let sep_style = Style::default().fg(crate::ui::theme::dark_gray());
    let tone_style = |tone: ReadinessTone, bold: bool| {
        let color = match tone {
            ReadinessTone::Ready => crate::ui::theme::green(),
            ReadinessTone::Info => crate::ui::theme::cyan(),
            ReadinessTone::Warning => crate::ui::theme::yellow(),
            ReadinessTone::Danger => crate::ui::theme::red(),
            ReadinessTone::Muted => crate::ui::theme::dark_gray(),
        };
        let style = Style::default().fg(color);
        if bold {
            style.add_modifier(Modifier::BOLD)
        } else {
            style
        }
    };

    let mut spans = Vec::new();
    for (idx, item) in summary.items.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(" · ", sep_style));
        }
        let (text, style) = match item.kind {
            ReadinessItemKind::Ready => (
                format!(
                    "{} ready to merge",
                    crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Success)
                ),
                tone_style(ReadinessTone::Ready, true),
            ),
            ReadinessItemKind::AutoMerge => {
                let label = if summary.items.len() == 1 {
                    format!(
                        "{} auto-merge on",
                        crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Success)
                    )
                } else {
                    "auto-merge".to_string()
                };
                (
                    label,
                    tone_style(ReadinessTone::Info, summary.items.len() == 1),
                )
            }
            ReadinessItemKind::Merged => (
                format!("{} merged", crate::ui::icons::merged_symbol()),
                Style::default()
                    .fg(crate::ui::theme::magenta())
                    .add_modifier(Modifier::BOLD),
            ),
            ReadinessItemKind::Closed => (
                format!(
                    "{} closed",
                    crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Failure)
                ),
                tone_style(ReadinessTone::Danger, true),
            ),
            ReadinessItemKind::ChecksFailed => {
                let fail_icon = crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Failure);
                let failed = pr
                    .check_runs
                    .iter()
                    .filter(|run| run.state == ChecksState::Failure)
                    .count();
                let label = if failed > 0 {
                    format!("{fail_icon} {failed}/{} checks", pr.check_runs.len())
                } else {
                    format!("{fail_icon} checks failing")
                };
                (label, tone_style(ReadinessTone::Danger, true))
            }
            ReadinessItemKind::ChecksPending => {
                let pending = pr
                    .check_runs
                    .iter()
                    .filter(|run| run.state == ChecksState::Pending)
                    .count();
                if pr.has_only_pending_checks() {
                    let pending_icon =
                        crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Pending);
                    let label = format!("{pending_icon} {pending}/{} pending", pr.check_runs.len());
                    (label, Style::default().fg(crate::ui::theme::blue()))
                } else {
                    let running_icon =
                        crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Running);
                    let label = if pending > 0 {
                        format!("{running_icon} {pending}/{} checks", pr.check_runs.len())
                    } else {
                        format!("{running_icon} checks pending")
                    };
                    (label, tone_style(ReadinessTone::Warning, false))
                }
            }
            ReadinessItemKind::ChecksLoading => {
                let icon = loading_spinner.unwrap_or("…");
                (format!("{icon} checks"), sep_style)
            }
            ReadinessItemKind::ChecksMissing => (
                format!("{} checks missing", crate::ui::icons::question_symbol()),
                sep_style,
            ),
            ReadinessItemKind::ChecksPassed => (
                format!(
                    "{} checks",
                    crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Success)
                ),
                tone_style(ReadinessTone::Ready, false),
            ),
            ReadinessItemKind::ReviewApproved => (
                format!(
                    "{} approved",
                    crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Success)
                ),
                tone_style(ReadinessTone::Ready, false),
            ),
            ReadinessItemKind::ChangesRequested => (
                format!(
                    "{} {}",
                    crate::ui::icons::reviewer_state_symbol(
                        crate::types::ReviewerState::ChangesRequested
                    ),
                    item.label
                ),
                tone_style(ReadinessTone::Danger, true),
            ),
            ReadinessItemKind::ReviewNeeded => (
                format!(
                    "{} {}",
                    crate::ui::icons::review_needed_symbol(),
                    item.label
                ),
                tone_style(ReadinessTone::Warning, false),
            ),
            ReadinessItemKind::Unresolved(count) => (
                format!(
                    "{} {count} unresolved",
                    crate::ui::icons::unresolved_comment_symbol()
                ),
                Style::default()
                    .fg(fg_comment_header())
                    .add_modifier(Modifier::BOLD),
            ),
            ReadinessItemKind::ConversationsLoading => {
                let icon = loading_spinner.unwrap_or("…");
                (format!("{icon} threads"), sep_style)
            }
            ReadinessItemKind::Draft => ("draft".to_string(), sep_style),
            ReadinessItemKind::Conflicts => (
                format!(
                    "{} conflicts",
                    crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Failure)
                ),
                tone_style(ReadinessTone::Danger, true),
            ),
            ReadinessItemKind::Behind => (
                format!("{} behind", crate::ui::icons::behind_symbol()),
                tone_style(ReadinessTone::Warning, false),
            ),
            ReadinessItemKind::Unstable => (
                format!("{} unstable", crate::ui::icons::alert_symbol()),
                tone_style(ReadinessTone::Warning, false),
            ),
            ReadinessItemKind::Hooks => (
                format!("{} waiting on hooks", crate::ui::icons::waiting_symbol()),
                tone_style(ReadinessTone::Warning, false),
            ),
            ReadinessItemKind::Blocked => (
                format!(
                    "{} blocked",
                    crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Failure)
                ),
                tone_style(ReadinessTone::Danger, true),
            ),
            ReadinessItemKind::Unknown => (
                format!("{} merge status", crate::ui::icons::question_symbol()),
                sep_style,
            ),
        };
        spans.push(Span::styled(text, style));
    }

    if let Some(action) = summary.next_action {
        spans.push(Span::styled(
            format!("  {} ", crate::ui::icons::arrow_right_symbol()),
            sep_style,
        ));
        spans.push(Span::styled(
            action.to_string(),
            Style::default().fg(crate::ui::theme::cyan()),
        ));
    }

    spans
}

pub(super) fn conversation_section_header(
    prefix: &Span<'static>,
    title: &str,
    max_width: usize,
) -> Line<'static> {
    let border_style = Style::default().fg(fg_comment_border());
    let title_style = Style::default().fg(crate::ui::theme::tree_group());
    let lead = "── ";
    let gap = " ";
    let used = super::helpers::display_width(lead)
        + super::helpers::display_width(title)
        + super::helpers::display_width(gap);
    let budget = max_width.saturating_sub(prefix.width());
    let rule = "─".repeat(budget.saturating_sub(used));
    Line::from(vec![
        prefix.clone(),
        Span::styled(lead, border_style),
        Span::styled(title.to_string(), title_style),
        Span::styled(gap, border_style),
        Span::styled(rule, border_style),
    ])
}

pub(super) fn conversation_overview_meta_lines(
    pr: &crate::types::PullRequest,
    prefix: &Span<'static>,
    show_readiness: bool,
    code_owner_groups: Option<&[rui_core::codeowners::OwnerGroup]>,
    loading_spinner: Option<&str>,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let value_style = Style::default().fg(meta_value_fg());
    let dim_style = Style::default().fg(crate::ui::theme::dark_gray());

    if show_readiness {
        let mut spans = vec![prefix.clone(), meta_row_label("Status")];
        spans.extend(conversation_status_spans(pr, loading_spinner));
        lines.push(Line::from(spans));
    }

    if !pr.head_ref_name.is_empty() {
        let branch_text = if pr.base_ref_name.is_empty() {
            pr.head_ref_name.clone()
        } else {
            format!(
                "{} {} {}",
                pr.base_ref_name,
                crate::ui::icons::arrow_left_symbol(),
                pr.head_ref_name
            )
        };
        let mut spans = vec![
            prefix.clone(),
            meta_row_label("Branch"),
            Span::styled(branch_text, value_style),
        ];
        if let (Some(position), Some(size)) = (pr.stack_position, pr.stack_size) {
            spans.push(Span::styled("  ·  stack ", dim_style));
            spans.push(Span::styled(format!("{position}/{size}"), value_style));
        }
        lines.push(Line::from(spans));
    }

    let human_reviewers: Vec<_> = pr
        .reviewers
        .iter()
        .filter(|reviewer| !reviewer.is_bot)
        .cloned()
        .collect();
    let approval_quota = (pr.required_approving_review_count > 0).then(|| {
        format!(
            "{}/{}",
            pr.approved_review_count(),
            pr.required_approving_review_count
        )
    });
    let review_required_without_reviewers = human_reviewers.is_empty()
        && (approval_quota.is_some()
            || matches!(
                pr.review_decision.as_deref(),
                Some("REVIEW_REQUIRED") | Some("CHANGES_REQUESTED")
            ));

    if !human_reviewers.is_empty() {
        let mut spans = vec![prefix.clone(), meta_row_label("Reviewers")];
        spans.extend(crate::ui::reviewer_spans(&human_reviewers, None));
        if let Some(quota) = approval_quota {
            spans.push(Span::styled(format!("({quota})"), dim_style));
        }
        lines.push(Line::from(spans));
    } else if review_required_without_reviewers {
        let text = match approval_quota {
            Some(quota) => format!("{quota} required"),
            None => "review required".to_string(),
        };
        lines.push(Line::from(vec![
            prefix.clone(),
            meta_row_label("Reviewers"),
            Span::styled(text, value_style),
        ]));
    }

    match code_owner_groups {
        Some(groups) if !groups.is_empty() => {
            let mut sorted: Vec<_> = groups.iter().collect();
            sorted.sort_by_key(|group| (!group.approved, group.owners.len()));
            let mut spans = vec![prefix.clone(), meta_row_label("Owners")];
            for group in sorted {
                let label = group
                    .owners
                    .iter()
                    .map(|owner| owner.rsplit('/').next().unwrap_or(owner))
                    .collect::<Vec<_>>()
                    .join("/");
                let color = if group.approved {
                    crate::ui::theme::green()
                } else {
                    crate::ui::theme::yellow()
                };
                spans.push(Span::styled(
                    format!(
                        "{} {} ",
                        crate::ui::icons::owner_state_symbol(group.approved),
                        label
                    ),
                    Style::default().fg(color),
                ));
            }
            lines.push(Line::from(spans));
        }
        Some(_) if pr.requires_code_owner_reviews => {
            lines.push(Line::from(vec![
                prefix.clone(),
                meta_row_label("Owners"),
                Span::styled("none", dim_style),
            ]));
        }
        None if pr.requires_code_owner_reviews => {
            let loading = match loading_spinner {
                Some(spinner) => format!("{spinner} loading..."),
                None => "loading...".to_string(),
            };
            lines.push(Line::from(vec![
                prefix.clone(),
                meta_row_label("Owners"),
                Span::styled(loading, dim_style),
            ]));
        }
        _ => {}
    }

    if !pr.labels.is_empty() {
        let mut spans = vec![prefix.clone(), meta_row_label("Labels")];
        for (i, label) in pr.labels.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(
                format!("[{}]", label.name),
                Style::default().fg(crate::ui::label_color(
                    label
                        .color
                        .map_or(crate::ui::theme::dark_gray(), |(r, g, b)| {
                            ratatui::style::Color::Rgb(r, g, b)
                        }),
                )),
            ));
        }
        lines.push(Line::from(spans));
    }

    lines
}

pub(super) struct OverviewFacetPill {
    spans: Vec<Span<'static>>,
    target: crate::app::screen_links::ClickTarget,
}

pub(super) struct OverviewFacetContext {
    pub(super) is_local: bool,
    pub(super) total_comments: usize,
    pub(super) comments_loading: bool,
    pub(super) spinner: &'static str,
    pub(super) commit_count: usize,
}

pub(super) fn overview_facet_pills(
    pr: &crate::types::PullRequest,
    ctx: &OverviewFacetContext,
) -> Vec<OverviewFacetPill> {
    use crate::app::screen_links::ClickTarget;
    use crate::types::ChecksState;
    use crate::ui::icons::{CiIconKind, ci_symbol, unresolved_comment_symbol};

    let key_style = Style::default()
        .fg(crate::ui::theme::cyan())
        .add_modifier(Modifier::BOLD);
    let label_style = Style::default().fg(meta_value_fg());
    let dim_style = Style::default().fg(crate::ui::theme::dark_gray());

    let mut pills = Vec::new();
    if !ctx.is_local {
        let mut spans = vec![
            Span::styled("vc", key_style),
            Span::styled(" Checks", label_style),
        ];
        if !pr.check_runs.is_empty() {
            let total = pr.check_runs.len();
            let failed = pr
                .check_runs
                .iter()
                .filter(|run| run.state == ChecksState::Failure)
                .count();
            let running = pr.check_runs.iter().filter(|run| run.is_running()).count();
            let pending = pr
                .check_runs
                .iter()
                .filter(|run| run.state == ChecksState::Pending)
                .count();
            if failed > 0 {
                spans.push(Span::styled(
                    format!(" {} {failed}/{total}", ci_symbol(CiIconKind::Failure)),
                    Style::default()
                        .fg(crate::ui::theme::red())
                        .add_modifier(Modifier::BOLD),
                ));
            } else if running > 0 {
                spans.push(Span::styled(
                    format!(" {} {running}/{total}", ci_symbol(CiIconKind::Running)),
                    Style::default().fg(crate::ui::theme::yellow()),
                ));
            } else if pending > 0 {
                spans.push(Span::styled(
                    format!(" {} {pending}/{total}", ci_symbol(CiIconKind::Pending)),
                    Style::default().fg(crate::ui::theme::blue()),
                ));
            } else {
                spans.push(Span::styled(
                    format!(" {} {total}", ci_symbol(CiIconKind::Success)),
                    Style::default().fg(crate::ui::theme::green()),
                ));
            }
        } else if pr.checks_state != ChecksState::Unknown {
            let (icon, color) = pr.checks_icon();
            spans.push(Span::styled(
                format!(" {}", icon.trim()),
                Style::default().fg(color),
            ));
        }
        pills.push(OverviewFacetPill {
            spans,
            target: ClickTarget::ReviewOpenCi,
        });
    }

    {
        let mut spans = vec![
            Span::styled("vt", key_style),
            Span::styled(" Comments", label_style),
        ];
        if !ctx.is_local && pr.unresolved_threads_hydrated && pr.unresolved_review_thread_count > 0
        {
            spans.push(Span::styled(
                format!(
                    " {} {}",
                    unresolved_comment_symbol(),
                    pr.unresolved_review_thread_count
                ),
                Style::default()
                    .fg(fg_comment_header())
                    .add_modifier(Modifier::BOLD),
            ));
        } else if ctx.total_comments > 0 {
            spans.push(Span::styled(format!(" {}", ctx.total_comments), dim_style));
        } else if ctx.comments_loading {
            spans.push(Span::styled(
                format!(" {}", ctx.spinner),
                Style::default().fg(crate::ui::theme::yellow()),
            ));
        }
        pills.push(OverviewFacetPill {
            spans,
            target: ClickTarget::ReviewOpenComments,
        });
    }

    {
        let mut spans = vec![
            Span::styled("vl", key_style),
            Span::styled(" Commits", label_style),
        ];
        if ctx.commit_count > 0 {
            spans.push(Span::styled(format!(" {}", ctx.commit_count), dim_style));
        }
        pills.push(OverviewFacetPill {
            spans,
            target: ClickTarget::ReviewOpenCommits,
        });
    }

    pills
}

pub(super) type FacetClickSpec = (usize, usize, usize, crate::app::screen_links::ClickTarget);

pub(super) fn conversation_overview_facet_rows(
    pr: &crate::types::PullRequest,
    prefix: &Span<'static>,
    max_width: usize,
    ctx: &OverviewFacetContext,
) -> (Vec<Line<'static>>, Vec<FacetClickSpec>) {
    let pills = overview_facet_pills(pr, ctx);
    if pills.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let sep = "  ·  ";
    let sep_w = super::helpers::display_width(sep);
    let sep_style = Style::default().fg(crate::ui::theme::dark_gray());
    let label_span = meta_row_label("Views");
    let indent_width = prefix.width() + label_span.width();
    let indent_text = " ".repeat(indent_width);

    let mut lines = Vec::new();
    let mut clicks = Vec::new();
    let mut cur_spans = vec![prefix.clone(), label_span];
    let mut cur_w = indent_width;
    let mut first_in_line = true;

    for pill in pills {
        let pill_w: usize = pill
            .spans
            .iter()
            .map(|s| super::helpers::display_width(s.content.as_ref()))
            .sum();
        let needed = if first_in_line {
            pill_w
        } else {
            sep_w + pill_w
        };
        if !first_in_line && cur_w + needed > max_width {
            lines.push(Line::from(cur_spans));
            cur_spans = vec![Span::raw(indent_text.clone())];
            cur_w = indent_width;
            first_in_line = true;
        }
        if !first_in_line {
            cur_spans.push(Span::styled(sep, sep_style));
            cur_w += sep_w;
        }
        let line_idx = lines.len();
        clicks.push((line_idx, cur_w, pill_w, pill.target));
        cur_spans.extend(pill.spans);
        cur_w += pill_w;
        first_in_line = false;
    }
    if !first_in_line {
        lines.push(Line::from(cur_spans));
    }

    (lines, clicks)
}

pub(super) fn abbreviate_root_prefix(prefix: &str, max_width: usize) -> String {
    if super::helpers::display_width(prefix) <= max_width {
        return prefix.to_string();
    }
    let parts: Vec<&str> = prefix.split('/').collect();
    if parts.len() >= 3 {
        let compact = format!("{}/…/{}", parts[0], parts[parts.len() - 1]);
        if super::helpers::display_width(&compact) <= max_width {
            return compact;
        }
    }
    truncate_str(prefix, max_width)
}

pub(super) fn change_ratio_bar_spans(
    substantive: usize,
    mechanical: usize,
    low_signal: usize,
    generated: usize,
    width: usize,
) -> Vec<Span<'static>> {
    let counts = [substantive, mechanical, low_signal, generated];
    let total: usize = counts.iter().sum();
    if total == 0 || width == 0 {
        return Vec::new();
    }

    let mut cells = [0usize; 4];
    for i in 0..4 {
        if counts[i] > 0 {
            cells[i] = ((counts[i] * width) / total).max(1);
        }
    }
    let mut sum: usize = cells.iter().sum();
    while sum > width {
        if let Some((idx, _)) = cells
            .iter()
            .enumerate()
            .filter(|(_, c)| **c > 1)
            .max_by_key(|(_, c)| **c)
        {
            cells[idx] -= 1;
            sum -= 1;
        } else {
            break;
        }
    }
    while sum < width {
        if let Some((idx, _)) = counts
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0)
            .max_by_key(|(i, count)| (*count * width).saturating_sub(cells[*i] * total))
        {
            cells[idx] += 1;
            sum += 1;
        } else {
            break;
        }
    }

    let glyphs = [
        ("━", Style::default().fg(crate::ui::theme::green())),
        ("━", Style::default().fg(crate::ui::theme::cyan())),
        ("─", Style::default().fg(crate::ui::theme::dark_gray())),
        ("─", Style::default().fg(crate::ui::theme::border())),
    ];
    let mut spans = Vec::new();
    for (idx, count) in cells.into_iter().enumerate() {
        if count > 0 {
            spans.push(Span::styled(glyphs[idx].0.repeat(count), glyphs[idx].1));
        }
    }
    spans
}

pub(super) fn format_package_peers(peers: &[String]) -> String {
    let shown: Vec<&str> = peers.iter().take(2).map(String::as_str).collect();
    let mut text = shown.join(", ");
    if peers.len() > 2 {
        text.push_str(&format!(" +{}", peers.len() - 2));
    }
    text
}

pub(super) struct ChangeMapRow {
    pub(super) line: Line<'static>,
    pub(super) jump_target: Option<crate::app::ConversationJumpTarget>,
}

impl ChangeMapRow {
    fn plain(line: Line<'static>) -> Self {
        Self {
            line,
            jump_target: None,
        }
    }

    fn jump(line: Line<'static>, target: crate::app::ConversationJumpTarget) -> Self {
        Self {
            line,
            jump_target: Some(target),
        }
    }
}

pub(super) fn format_ref_badge(fan_in: usize) -> String {
    if fan_in == 1 {
        "1 ref".to_string()
    } else {
        format!("{fan_in} refs")
    }
}

pub(super) fn conversation_change_overview_loading_rows(
    prefix: &Span<'static>,
    spinner: &str,
) -> Vec<ChangeMapRow> {
    let title_style = Style::default()
        .fg(crate::ui::theme::white())
        .add_modifier(Modifier::BOLD);
    let dim_style = Style::default().fg(crate::ui::theme::dark_gray());

    vec![ChangeMapRow::plain(Line::from(vec![
        prefix.clone(),
        Span::styled(
            format!("{} ", crate::ui::icons::group_chevron(true)),
            dim_style,
        ),
        Span::styled("Change Map", title_style),
        Span::raw("  "),
        Span::styled(format!("{spinner} loading..."), dim_style),
    ]))]
}

pub(super) fn conversation_change_overview_rows(
    overview: &crate::review_overview::ReviewOverview,
    prefix: &Span<'static>,
    max_width: usize,
    expanded: bool,
) -> Vec<ChangeMapRow> {
    if overview.is_empty() {
        return Vec::new();
    }

    let has_details = !overview.packages.is_empty()
        || !overview.renames.is_empty()
        || overview.total_key_symbols > 0;
    let show_expanded = expanded && has_details;

    let border_style = Style::default().fg(fg_comment_border());
    let title_style = Style::default()
        .fg(crate::ui::theme::white())
        .add_modifier(Modifier::BOLD);
    let dir_style = Style::default()
        .fg(crate::ui::theme::white())
        .add_modifier(Modifier::BOLD);
    let file_style = Style::default().fg(meta_value_fg());
    let dim_style = Style::default().fg(crate::ui::theme::dark_gray());
    let kind_style = Style::default().fg(crate::ui::theme::gray());
    let symbol_style = Style::default().fg(crate::ui::theme::cyan());
    let caller_hot_style = Style::default()
        .fg(crate::ui::theme::yellow())
        .add_modifier(Modifier::BOLD);
    let added_style = Style::default().fg(crate::ui::theme::green());
    let removed_style = Style::default().fg(crate::ui::theme::red());
    let inner_budget = max_width.saturating_sub(prefix.width() + 2).max(20);
    let rail = Span::styled("│ ", border_style);

    let mut rows = Vec::new();

    // Header:
    // Collapsed: ▸ Change Map  ━━━━━━──  20 core · 7 gen  (Enter)
    // Expanded:  ▾ Change Map  ━━━━━━──  20 core · 7 gen  root: server/…/internal/
    let marker = if !has_details {
        format!(
            "{} ",
            crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Unknown)
        )
    } else {
        format!("{} ", crate::ui::icons::group_chevron(!show_expanded))
    };
    let mut header_spans = vec![
        prefix.clone(),
        Span::styled(
            marker,
            if has_details {
                kind_style
            } else {
                border_style
            },
        ),
        Span::styled("Change Map", title_style),
        Span::raw("  "),
    ];
    let bar_width = if inner_budget >= 64 { 8 } else { 6 };
    header_spans.extend(change_ratio_bar_spans(
        overview.substantive_files,
        overview.mechanical_files,
        overview.low_signal_files,
        overview.generated_files,
        bar_width,
    ));
    header_spans.push(Span::raw("  "));

    let buckets = [
        (overview.substantive_files, "core", true),
        (overview.mechanical_files, "mech", false),
        (overview.low_signal_files, "low", false),
        (overview.generated_files, "gen", false),
    ];
    let mut first_bucket = true;
    for (count, label, bold) in buckets {
        if count == 0 {
            continue;
        }
        if !first_bucket {
            header_spans.push(Span::styled(" · ", dim_style));
        }
        first_bucket = false;
        let num_style = if bold { title_style } else { file_style };
        header_spans.push(Span::styled(count.to_string(), num_style));
        header_spans.push(Span::styled(format!(" {label}"), dim_style));
    }
    if show_expanded {
        if let Some(root) = overview.shared_root_prefix.as_deref() {
            let used: usize = header_spans
                .iter()
                .skip(1)
                .map(|s| super::helpers::display_width(s.content.as_ref()))
                .sum();
            let root_budget = inner_budget.saturating_sub(used + 9);
            if root_budget >= 8 {
                let short_root = abbreviate_root_prefix(root, root_budget);
                header_spans.push(Span::styled(format!("  root: {short_root}/"), dim_style));
            }
        }
    } else if has_details {
        header_spans.push(Span::styled("  (Enter)", dim_style));
    }

    rows.push(ChangeMapRow {
        line: Line::from(header_spans),
        jump_target: has_details.then_some(crate::app::ConversationJumpTarget::ToggleChangeMap),
    });

    if !show_expanded {
        return rows;
    }

    if !overview.packages.is_empty() {
        let has_dep_order = overview.packages.len() >= 2
            && overview
                .packages
                .iter()
                .any(|pkg| !pkg.used_by_packages.is_empty() || !pkg.uses_packages.is_empty());
        let guide = if has_dep_order {
            format!(
                "Reading order: base {} caller  ·  Enter: jump",
                crate::ui::icons::arrow_right_symbol()
            )
        } else if overview.packages.len() >= 2 {
            "Reading order: highest impact first  ·  Enter: jump".to_string()
        } else {
            "Enter: jump to file or symbol".to_string()
        };
        rows.push(ChangeMapRow::plain(Line::from(vec![
            prefix.clone(),
            rail.clone(),
            Span::styled(truncate_str(&guide, inner_budget), dim_style),
        ])));
    }

    if !overview.renames.is_empty() {
        let arrow = crate::ui::icons::arrow_right_symbol();
        let shown: Vec<String> = overview
            .renames
            .iter()
            .take(3)
            .map(|(old, new)| format!("{old} {arrow} {new}"))
            .collect();
        let mut text = shown.join(", ");
        if overview.renames.len() > 3 {
            text.push_str(&format!(" (+{} more)", overview.renames.len() - 3));
        }
        rows.push(ChangeMapRow::plain(Line::from(vec![
            prefix.clone(),
            rail.clone(),
            Span::styled(
                format!("{} ", crate::ui::icons::rename_symbol()),
                symbol_style,
            ),
            Span::styled(
                truncate_str(&text, inner_budget.saturating_sub(4)),
                file_style,
            ),
        ])));
    }

    // Align ref-count badges vertically across all displayed symbols.
    let sym_col_width = overview
        .packages
        .iter()
        .flat_map(|pkg| pkg.symbols.iter())
        .map(|sym| {
            super::helpers::display_width(sym.kind) + 1 + super::helpers::display_width(&sym.name)
        })
        .max()
        .unwrap_or(0)
        .clamp(16, inner_budget.saturating_sub(18).clamp(16, 34));

    let mut shown_symbols = 0usize;
    for (pkg_idx, pkg) in overview.packages.iter().enumerate() {
        if pkg_idx > 0 || !overview.renames.is_empty() {
            rows.push(ChangeMapRow::plain(Line::from(vec![
                prefix.clone(),
                Span::styled("│", border_style),
            ])));
        }

        // Package line: │ 1. domain/item/  update_item.go  +142 -18  used by handler/grpc
        let pkg_label = if pkg.package == "." {
            "./".to_string()
        } else {
            format!("{}/", pkg.package)
        };
        let mut pkg_spans = vec![
            prefix.clone(),
            rail.clone(),
            Span::styled(format!("{}. ", pkg_idx + 1), kind_style),
            Span::styled(pkg_label, dir_style),
            Span::raw("  "),
            Span::styled(pkg.lead_file_name.clone(), file_style),
        ];
        if pkg.added > 0 || pkg.removed > 0 {
            pkg_spans.push(Span::raw("  "));
            pkg_spans.push(Span::styled(format!("+{}", pkg.added), added_style));
            pkg_spans.push(Span::raw(" "));
            pkg_spans.push(Span::styled(format!("-{}", pkg.removed), removed_style));
        }

        let relation_hint = if !pkg.used_by_packages.is_empty() {
            Some(format!(
                "used by {}",
                format_package_peers(&pkg.used_by_packages)
            ))
        } else if !pkg.uses_packages.is_empty() {
            Some(format!("uses {}", format_package_peers(&pkg.uses_packages)))
        } else if !pkg.moved_with_packages.is_empty() {
            Some(format!(
                "moved with {}",
                format_package_peers(&pkg.moved_with_packages)
            ))
        } else {
            None
        };
        if let Some(hint) = relation_hint {
            let used: usize = pkg_spans
                .iter()
                .skip(2)
                .map(|s| super::helpers::display_width(s.content.as_ref()))
                .sum();
            let remaining = inner_budget.saturating_sub(used + 2);
            if remaining >= 8 {
                pkg_spans.push(Span::raw("  "));
                pkg_spans.push(Span::styled(truncate_str(&hint, remaining), dim_style));
            }
        }
        rows.push(ChangeMapRow::jump(
            Line::from(pkg_spans),
            crate::app::ConversationJumpTarget::File(pkg.lead_file_index),
        ));

        let total_leaves = pkg.symbols.len() + usize::from(pkg.other_file_count > 0);
        for (sym_idx, sym) in pkg.symbols.iter().enumerate() {
            shown_symbols += 1;
            let is_last = sym_idx + 1 == total_leaves;
            let branch = if is_last { "  └─ " } else { "  ├─ " };
            let name_budget =
                sym_col_width.saturating_sub(super::helpers::display_width(sym.kind) + 1);
            let display_name = truncate_str(&sym.name, name_budget.max(6));
            let text_w = super::helpers::display_width(sym.kind)
                + 1
                + super::helpers::display_width(&display_name);
            let pad = sym_col_width.saturating_sub(text_w);

            let mut spans = vec![
                prefix.clone(),
                rail.clone(),
                Span::styled(branch, border_style),
                Span::styled(format!("{} ", sym.kind), kind_style),
                Span::styled(display_name, symbol_style),
            ];
            if sym.fan_in > 0 {
                spans.push(Span::raw(" ".repeat(pad + 2)));
                let badge_style = if sym.fan_in >= 2 {
                    caller_hot_style
                } else {
                    dim_style
                };
                spans.push(Span::styled(format_ref_badge(sym.fan_in), badge_style));
            }
            rows.push(ChangeMapRow::jump(
                Line::from(spans),
                crate::app::ConversationJumpTarget::Symbol {
                    file_index: sym.file_index,
                    diff_idx: sym.diff_idx,
                    name: sym.name.clone(),
                },
            ));
        }

        if pkg.other_file_count > 0 {
            let noun = if pkg.other_file_count == 1 {
                "other file"
            } else {
                "other files"
            };
            let line = Line::from(vec![
                prefix.clone(),
                rail.clone(),
                Span::styled("  └─ ", border_style),
                Span::styled(format!("+{} {noun}", pkg.other_file_count), dim_style),
            ]);
            rows.push(ChangeMapRow {
                line,
                jump_target: pkg
                    .first_other_file_index
                    .map(crate::app::ConversationJumpTarget::File),
            });
        }
    }

    // Footer: └─ +21 symbols (gs outline) · 10 linked files across 3 packages
    let mut footer_parts = Vec::new();
    let remaining_symbols = overview.total_key_symbols.saturating_sub(shown_symbols);
    if remaining_symbols > 0 {
        footer_parts.push(format!("+{remaining_symbols} symbols (gs outline)"));
    } else if overview.total_key_symbols > 0 {
        footer_parts.push("gs outline".to_string());
    }
    let remaining_packages = overview
        .total_packages
        .saturating_sub(overview.packages.len());
    if remaining_packages > 0 {
        let noun = if remaining_packages == 1 {
            "package"
        } else {
            "packages"
        };
        footer_parts.push(format!("+{remaining_packages} more {noun}"));
    }
    if overview.linked_file_count >= 2 {
        let pkg_noun = if overview.total_packages == 1 {
            "package"
        } else {
            "packages"
        };
        footer_parts.push(format!(
            "{} linked files across {} {pkg_noun}",
            overview.linked_file_count,
            overview.total_packages.max(1)
        ));
    }

    let footer_text = footer_parts.join(" · ");
    let mut footer_spans = vec![prefix.clone(), Span::styled("└─ ", border_style)];
    if !footer_text.is_empty() {
        footer_spans.push(Span::styled(
            truncate_str(&footer_text, inner_budget.saturating_sub(2)),
            dim_style,
        ));
    }
    rows.push(ChangeMapRow {
        line: Line::from(footer_spans),
        jump_target: (overview.total_key_symbols > 0)
            .then_some(crate::app::ConversationJumpTarget::SymbolOutline),
    });

    rows
}
