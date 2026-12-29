use crate::types::{CheckRunPresentation as _, PullRequestPresentation as _};
use mat::ImagePlacement;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{List, ListItem, Paragraph},
};
use ratatui_image::{
    Resize,
    picker::{Picker, ProtocolType},
};

use std::collections::HashMap;

use crate::app::{App, ImageState};
use crate::types::{DiffFocus, ReactionTarget, Screen, TimelineEntry, format_datetime};

use super::syntax::review_border;

/// A `ListItem` that keeps its text readable, so diff search can match the
/// rows the conversation panel actually shows.
struct ConversationRow<'a> {
    content: Text<'a>,
    style: Style,
}

impl<'a> ConversationRow<'a> {
    fn new(content: impl Into<Text<'a>>) -> Self {
        Self {
            content: content.into(),
            style: Style::default(),
        }
    }

    fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    fn plain_text(&self) -> String {
        self.content
            .lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect()
    }

    fn into_list_item(self) -> ListItem<'a> {
        ListItem::new(self.content).style(self.style)
    }
}

pub(super) fn format_reactions(reactions: &HashMap<String, u64>) -> Option<Line<'static>> {
    super::helpers::reaction_summary_spans(reactions).map(Line::from)
}

fn meta_row_label(label: &str) -> Span<'static> {
    Span::styled(
        format!("{label:<9} "),
        Style::default().fg(crate::ui::theme::dark_gray()),
    )
}

fn meta_value_fg() -> Color {
    crate::ui::theme::text_body()
}

fn description_reaction_lines(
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

fn ci_summary_label(pr: &crate::types::PullRequest) -> &'static str {
    use crate::types::ChecksState;

    match pr.checks_state {
        ChecksState::Success => "All checks passed",
        ChecksState::Failure => "Some checks failed",
        ChecksState::Pending if pr.has_only_pending_checks() => "Checks pending",
        ChecksState::Pending => "Checks in progress",
        ChecksState::Unknown => "Checks",
    }
}

fn ci_run_duration_label(run: &crate::types::CheckRun) -> String {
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

fn conversation_status_spans(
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

fn conversation_section_header(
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

fn conversation_overview_meta_lines(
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

struct OverviewFacetPill {
    spans: Vec<Span<'static>>,
    target: crate::app::screen_links::ClickTarget,
}

struct OverviewFacetContext {
    is_local: bool,
    total_comments: usize,
    comments_loading: bool,
    spinner: &'static str,
    commit_count: usize,
}

fn overview_facet_pills(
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

type FacetClickSpec = (usize, usize, usize, crate::app::screen_links::ClickTarget);

fn conversation_overview_facet_rows(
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

fn abbreviate_root_prefix(prefix: &str, max_width: usize) -> String {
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

fn change_ratio_bar_spans(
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

fn format_package_peers(peers: &[String]) -> String {
    let shown: Vec<&str> = peers.iter().take(2).map(String::as_str).collect();
    let mut text = shown.join(", ");
    if peers.len() > 2 {
        text.push_str(&format!(" +{}", peers.len() - 2));
    }
    text
}

struct ChangeMapRow {
    line: Line<'static>,
    jump_target: Option<crate::app::ConversationJumpTarget>,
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

fn format_ref_badge(fan_in: usize) -> String {
    if fan_in == 1 {
        "1 ref".to_string()
    } else {
        format!("{fan_in} refs")
    }
}

fn conversation_change_overview_loading_rows(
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

fn conversation_change_overview_rows(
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

use super::helpers::{card_header, truncate_str, wrap_line};
use super::markdown::{ContentBlock, IMAGE_HEIGHT, VIDEO_HEIGHT, is_rendered_table_line};
mod markdown_content;
use super::syntax::{
    bg_added, bg_card_header, bg_context, bg_hunk_header, bg_removed, cursor_bg, fg_code_quote_bar,
    fg_comment_bar, fg_comment_body, fg_comment_border, fg_comment_header, fg_line_number,
    fg_markdown_body, find_syntax, highlight_code_snippet_lines, highlight_content,
    highlight_context,
};
use markdown_content::{
    ConversationMarkdownWidth, conversation_markdown_blocks, conversation_markdown_content_width,
    description_markdown_width, description_source_lines,
    markdown_block_starts_before_viewport_end, markdown_may_exceed_line_estimate,
    should_render_markdown_block,
};

/// Rows the conversation list reserves for an image.
///
/// A loading image stays compact until its dimensions are known. Once loaded,
/// `image_slot_rows_for_state` reserves the fitted height for the actual image.
pub(super) fn image_slot_rows(state: Option<&ImageState>) -> usize {
    match state {
        Some(ImageState::Loaded(_)) => IMAGE_HEIGHT as usize,
        _ => 1,
    }
}

fn terminal_is_tmux() -> bool {
    std::env::var("TERM").is_ok_and(|term| term.starts_with("tmux"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|program| program == "tmux")
}

/// Refitting into the fitted slot rounds to another size and re-sends the pixels every frame.
fn image_fit_area(x: u16, y: u16, width: u16) -> Rect {
    Rect::new(x, y, width, IMAGE_HEIGHT)
}

fn loaded_image_slot_rows(
    loaded: &mut crate::app::LoadedImage,
    width: u16,
    picker: &Picker,
) -> usize {
    if width == 0 {
        return 1;
    }

    let area = image_fit_area(0, 0, width);
    let height = match picker.protocol_type() {
        ProtocolType::Kitty => loaded
            .kitty_placement(picker.font_size(), area, terminal_is_tmux())
            .map(|(placement, _, _)| placement.height),
        _ => {
            let protocol = loaded.protocol_mut(picker);
            protocol
                .needs_resize(&Resize::Fit(None), area)
                .map(|placement| placement.height)
                .or_else(|| Some(protocol.area().height))
        }
    };

    usize::from(height.unwrap_or(IMAGE_HEIGHT).clamp(1, IMAGE_HEIGHT))
}

pub(super) fn image_slot_rows_for_state(
    state: Option<&mut ImageState>,
    width: u16,
    picker: Option<&Picker>,
) -> usize {
    match state {
        Some(ImageState::Loaded(loaded)) => picker
            .map(|picker| loaded_image_slot_rows(loaded, width, picker))
            .unwrap_or(IMAGE_HEIGHT as usize),
        Some(state) => image_slot_rows(Some(&*state)),
        None => 1,
    }
}

pub(super) fn render_image_overlays(
    frame: &mut Frame,
    app: &App,
    image_positions: &[ImagePlacement],
    inner: Rect,
    scroll: usize,
) {
    if image_positions.is_empty() || app.agent_terminal_covers_frame(frame.area().width) {
        return;
    }

    let visible_height = inner.height as usize;
    let mut cache = app.image_cache().borrow_mut();
    for image in image_positions {
        let item_idx = &image.row;
        let url = &image.url;
        if *item_idx >= scroll + visible_height || item_idx.saturating_add(image.height) <= scroll {
            continue;
        }
        let Some(picker) = app.image_picker_ref() else {
            continue;
        };
        let Some(ImageState::Loaded(loaded)) = cache.get_mut(url) else {
            continue;
        };
        let slot_rows = image.height.min(u16::MAX as usize) as u16;
        let img_end = item_idx + usize::from(slot_rows);
        if *item_idx >= scroll + visible_height || img_end <= scroll {
            continue;
        }
        let screen_y = if *item_idx >= scroll {
            inner.y + (*item_idx - scroll) as u16
        } else {
            inner.y
        };
        let available_h = (inner.y + inner.height).saturating_sub(screen_y);
        let column = image.column.min(inner.width as usize) as u16;
        let width = image.width.min(usize::from(inner.width - column)) as u16;
        if width == 0 {
            continue;
        }
        let full_slot = if picker.protocol_type() == ProtocolType::Kitty {
            image_fit_area(inner.x + column, screen_y, width)
        } else {
            Rect::new(inner.x + column, screen_y, width, slot_rows)
        };
        let hidden_rows = u16::try_from(scroll.saturating_sub(*item_idx)).unwrap_or(u16::MAX);
        if loaded.render(
            frame,
            picker,
            full_slot,
            available_h,
            hidden_rows,
            !app.image_already_rendered(url),
        ) {
            app.mark_image_rendered(url);
            if app.conversation_media_url_at_cursor().as_deref() == Some(url.as_str())
                && app.diff_focus() == DiffFocus::DiffContent
                && app.pr_panel_view() != crate::types::PrPanelView::None
                && (app.diff_cursor() >= *item_idx && app.diff_cursor() < img_end)
            {
                let hint = if image.column > 0 {
                    " ←/→: select  zi: zoom "
                } else {
                    " zi: zoom "
                };
                let hint_width = unicode_width::UnicodeWidthStr::width(hint)
                    .min(usize::from(full_slot.width)) as u16;
                let hint_area = Rect::new(full_slot.x, screen_y, hint_width, 1);
                frame.render_widget(
                    Paragraph::new(hint).style(
                        Style::default()
                            .fg(crate::ui::theme::palette().overlay_badge_fg)
                            .bg(crate::ui::theme::palette().overlay_badge_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    hint_area,
                );
            }
        }
    }
}

/// Extract a mini diff snippet around a comment thread's target line.
pub(super) fn extract_code_context(
    thread: &crate::types::CommentThread,
    diff_files: &[crate::types::DiffFile],
    context_lines: usize,
) -> Vec<(crate::types::DiffLine, String)> {
    use crate::types::DiffLine as DL;

    let Some(file) = diff_files.iter().find(|f| f.path == thread.path) else {
        return Vec::new();
    };
    let Some(target_line) = thread.line.or(thread.original_line) else {
        return Vec::new();
    };
    let target_side = &thread.side;

    for hunk in &file.hunks {
        let Some((mut old_ln, mut new_ln)) = crate::types::parse_hunk_header(&hunk.header) else {
            continue;
        };
        for (i, dl) in hunk.lines.iter().enumerate() {
            let matches = match dl {
                DL::Context(_) => {
                    (target_side == "RIGHT" && new_ln == target_line)
                        || (target_side == "LEFT" && old_ln == target_line)
                }
                DL::Added(_) => target_side == "RIGHT" && new_ln == target_line,
                DL::Removed(_) => target_side == "LEFT" && old_ln == target_line,
                _ => false,
            };

            if matches {
                let start = i.saturating_sub(context_lines);
                let end = (i + context_lines + 1).min(hunk.lines.len());

                // Re-walk to compute line numbers for snippet
                let (mut s_old, mut s_new) =
                    crate::types::parse_hunk_header(&hunk.header).unwrap_or((1, 1));
                let mut result = Vec::new();
                for (j, line) in hunk.lines.iter().enumerate() {
                    if j >= start && j < end {
                        let ln_label = match line {
                            DL::Context(_) => format!("{s_new:>4}"),
                            DL::Added(_) => format!("{s_new:>4}"),
                            DL::Removed(_) => format!("{s_old:>4}"),
                            DL::Header(_) => "    ".to_string(),
                        };
                        result.push((line.clone(), ln_label));
                    }
                    match line {
                        DL::Context(_) => {
                            s_old += 1;
                            s_new += 1;
                        }
                        DL::Added(_) => s_new += 1,
                        DL::Removed(_) => s_old += 1,
                        _ => {}
                    }
                    if j >= end {
                        break;
                    }
                }
                return result;
            }

            match dl {
                DL::Context(_) => {
                    old_ln += 1;
                    new_ln += 1;
                }
                DL::Added(_) => new_ln += 1,
                DL::Removed(_) => old_ln += 1,
                _ => {}
            }
        }
    }
    Vec::new()
}

pub(super) fn draw_conversation(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    super::markdown::set_mermaid_width(area.width);
    let focused = app.diff_focus() == DiffFocus::DiffContent && !app.agent_terminal_focused();
    let border_style = review_border(focused);

    let timeline = app.timeline();
    let entry_count = timeline.len();
    let (title, show_overview, show_activity) = match app.pr_panel_view() {
        crate::types::PrPanelView::Conversation if app.description_source_visible() => {
            (" Overview · Markdown source ".to_string(), true, false)
        }
        crate::types::PrPanelView::Conversation => (" Overview ".to_string(), true, false),
        crate::types::PrPanelView::Activity => (format!(" Activity ({entry_count}) "), false, true),
        crate::types::PrPanelView::None => return,
    };
    let show_checks = false;
    let footer = if show_overview {
        let hint = if app.description_source_visible() {
            crate::ui::popup::popup_help(&[("vm", "rendered Description")])
        } else {
            crate::ui::popup::popup_help(&[("vm", "Markdown source")])
        };
        Some(crate::ui::popup::popup_help_line(&hint))
    } else {
        None
    };

    let search_active = app.is_diff_search_editing() || !app.diff_search_query().is_empty();
    let panel = super::panel::ReviewPanel {
        title: Some(Line::from(title)),
        footer,
        border_style,
        header: None,
        subheader: None,
        search: search_active.then(|| super::helpers::diff_search_line(app)),
    }
    .render(frame, area);
    let inner = panel.inner;
    let content_area = panel.content;

    app.clear_markdown_details_rows();
    let mut items: Vec<ConversationRow> = Vec::new();
    let mut quote_map: Vec<Option<(String, String)>> = Vec::new();
    let mut reply_map: Vec<Option<u64>> = Vec::new();
    let mut media_map: Vec<Option<String>> = Vec::new();
    let mut reaction_map: Vec<Option<ReactionTarget>> = Vec::new();
    let mut jump_map: Vec<Option<crate::app::ConversationJumpTarget>> = Vec::new();
    let body_max_w = inner.width.saturating_sub(4) as usize;
    let visible_scroll = app.diff_scroll();
    let visible_height = content_area.height as usize;
    let image_viewport_top = visible_scroll.saturating_sub(visible_height);
    let image_viewport_bottom = visible_scroll.saturating_add(visible_height.saturating_mul(2));
    let markdown_lazy_render = app.markdown_lazy_render() && !search_active;
    let diff_files = app.diff_files();

    // Track image positions: (item_index, url) for overlay rendering
    let mut image_positions: Vec<ImagePlacement> = Vec::new();

    // Helper: push content blocks into items, tracking images
    let push_content_blocks = |blocks: Vec<ContentBlock>,
                               items: &mut Vec<ConversationRow>,
                               image_positions: &mut Vec<ImagePlacement>,
                               media_map: &mut Vec<Option<String>>,
                               max_w: usize,
                               prefix: Option<Span<'static>>,
                               style: Option<Style>,
                               app: &App| {
        for block in blocks {
            match block {
                ContentBlock::Text(line) => {
                    let prefix_width = prefix.as_ref().map(|p| p.width()).unwrap_or(0);
                    let content_width = max_w.saturating_sub(prefix_width).max(1);
                    let wrapped_lines = if is_rendered_table_line(&line) {
                        vec![line]
                    } else {
                        wrap_line(line, content_width)
                    };
                    for wrapped in wrapped_lines {
                        let wrapped = if let Some(ref pfx) = prefix {
                            let mut spans = vec![pfx.clone()];
                            spans.extend(wrapped.spans);
                            Line::from(spans)
                        } else {
                            wrapped
                        };
                        let item = ConversationRow::new(wrapped);
                        items.push(if let Some(s) = style {
                            item.style(s)
                        } else {
                            item
                        });
                        media_map.push(None);
                    }
                }
                ContentBlock::Table(table) => {
                    let prefix_width = prefix.as_ref().map_or(0, |p| p.width());
                    let start = items.len();
                    let layout = super::table_images::layout_table_in_viewport(
                        &table,
                        max_w.saturating_sub(prefix_width).max(1),
                        app,
                        Some((start, image_viewport_top, image_viewport_bottom)),
                    );
                    let mut row_media = vec![None; layout.lines.len()];
                    for image in &layout.images {
                        for row in row_media.iter_mut().skip(image.row).take(image.height) {
                            if row.is_none() {
                                *row = Some(image.url.clone());
                            }
                        }
                    }
                    for line in layout.lines {
                        let mut spans = prefix.iter().cloned().collect::<Vec<_>>();
                        spans.extend(line.spans);
                        let item = ConversationRow::new(Line::from(spans));
                        items.push(if let Some(s) = style {
                            item.style(s)
                        } else {
                            item
                        });
                    }
                    media_map.extend(row_media);
                    image_positions.extend(layout.images.into_iter().map(|mut image| {
                        image.row += start;
                        image.column += prefix_width;
                        image
                    }));
                }
                ContentBlock::Image { url, alt } => {
                    let row_start = items.len();
                    let near_viewport = row_start.saturating_add(IMAGE_HEIGHT as usize)
                        >= image_viewport_top
                        && row_start <= image_viewport_bottom;
                    app.request_image_fetch_for_viewport(&url, near_viewport);
                    let picker = app.image_picker_ref();
                    let mut cache = app.image_cache().borrow_mut();
                    let (is_loaded, is_video, slot_rows, placeholder) = match cache.get_mut(&url) {
                        Some(state) if matches!(&*state, ImageState::Loaded(_)) => {
                            app.protect_image_for_frame(&url);
                            let slot_rows =
                                image_slot_rows_for_state(Some(state), content_area.width, picker);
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
                        let lines = [
                            placeholder,
                            format!("   {url}"),
                            "   Enter: open".to_string(),
                            String::new(),
                        ];
                        for (idx, text) in lines.into_iter().enumerate() {
                            let line = if text.is_empty() {
                                Line::from("")
                            } else {
                                Line::from(Span::styled(
                                    text,
                                    Style::default().fg(crate::ui::theme::palette().media_link_fg),
                                ))
                            };
                            items.push(ConversationRow::new(line));
                            media_map.push(Some(url.clone()));
                            if idx + 1 >= VIDEO_HEIGHT as usize {
                                break;
                            }
                        }
                    } else {
                        let start_idx = items.len();
                        let height = slot_rows;
                        for i in 0..height {
                            let line = if i == 0 && !is_loaded {
                                Line::from(Span::styled(
                                    placeholder.clone(),
                                    Style::default().fg(crate::ui::theme::dark_gray()),
                                ))
                            } else {
                                Line::from("")
                            };
                            items.push(ConversationRow::new(line));
                            media_map.push(Some(url.clone()));
                        }
                        if is_loaded {
                            image_positions.push(ImagePlacement {
                                row: start_idx,
                                column: 0,
                                width: content_area.width as usize,
                                height,
                                url,
                            });
                        }
                    }
                }
                ContentBlock::Video { url, alt } => {
                    let label = if alt.is_empty() { "video" } else { &alt };
                    let lines = [
                        format!("{}{label}", crate::ui::icons::video_marker()),
                        format!("   {url}"),
                        "   Enter: open".to_string(),
                        String::new(),
                    ];
                    for (idx, text) in lines.into_iter().enumerate() {
                        let line = if let Some(ref pfx) = prefix {
                            let mut spans = vec![pfx.clone()];
                            if !text.is_empty() {
                                spans.push(Span::styled(
                                    text,
                                    Style::default().fg(crate::ui::theme::palette().media_link_fg),
                                ));
                            }
                            Line::from(spans)
                        } else if text.is_empty() {
                            Line::from("")
                        } else {
                            Line::from(Span::styled(
                                text,
                                Style::default().fg(crate::ui::theme::palette().media_link_fg),
                            ))
                        };
                        let item = ConversationRow::new(line);
                        items.push(if let Some(s) = style {
                            item.style(s)
                        } else {
                            item
                        });
                        media_map.push(Some(url.clone()));
                        if idx + 1 >= VIDEO_HEIGHT as usize {
                            break;
                        }
                    }
                }
                ContentBlock::CodeSnippet {
                    url,
                    path,
                    start_line,
                    end_line,
                } => {
                    app.request_snippet_fetch(&url);
                    let cache = app.snippet_cache().borrow();
                    let state = cache.peek(&url);
                    let line_label = if let Some(end) = end_line {
                        format!("L{start_line}-L{end}")
                    } else {
                        format!("L{start_line}")
                    };
                    let header = format!("╭─ {path}#{line_label}");
                    let border_fg = crate::ui::theme::code_block_border_fg();
                    let border_style = Style::default().fg(border_fg);
                    items.push(ConversationRow::new(Line::from(Span::styled(
                        header,
                        border_style,
                    ))));
                    media_map.push(None);
                    match state {
                        Some(crate::app::SnippetState::Loading) => {
                            items.push(ConversationRow::new(Line::from(Span::styled(
                                "│",
                                border_style,
                            ))));
                            media_map.push(None);
                        }
                        Some(crate::app::SnippetState::Loaded(lines)) => {
                            for line in highlight_code_snippet_lines(
                                &path,
                                lines,
                                start_line,
                                end_line,
                                app.syntax_set(),
                                app.theme(),
                            ) {
                                for wrapped in wrap_line(line, max_w) {
                                    items.push(ConversationRow::new(wrapped));
                                    media_map.push(None);
                                }
                            }
                        }
                        Some(crate::app::SnippetState::Failed) => {
                            items.push(ConversationRow::new(Line::from(Span::styled(
                                "│ (failed to load)",
                                Style::default().fg(crate::ui::theme::dark_gray()),
                            ))));
                            media_map.push(None);
                        }
                        None => {
                            items.push(ConversationRow::new(Line::from(Span::styled(
                                "│ ...",
                                border_style,
                            ))));
                            media_map.push(None);
                        }
                    }
                    drop(cache);
                    items.push(ConversationRow::new(Line::from(Span::styled(
                        "╰───",
                        border_style,
                    ))));
                    media_map.push(None);
                }
                ContentBlock::Suggestion { lines } => {
                    let suggestion_bg = bg_added();
                    // Header
                    let header = Line::from(vec![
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
                    ]);
                    let header = if let Some(ref pfx) = prefix {
                        let mut spans = vec![pfx.clone()];
                        spans.extend(header.spans);
                        Line::from(spans)
                    } else {
                        header
                    };
                    items.push(ConversationRow::new(header));
                    media_map.push(None);

                    if lines.is_empty() {
                        let mut spans: Vec<Span<'static>> = Vec::new();
                        if let Some(ref pfx) = prefix {
                            spans.push(pfx.clone());
                        }
                        spans.push(Span::styled(
                            "  \u{258e}",
                            Style::default()
                                .fg(crate::ui::theme::green())
                                .bg(suggestion_bg),
                        ));
                        items.push(ConversationRow::new(Line::from(spans)));
                        media_map.push(None);
                    } else {
                        for line in &lines {
                            let mut spans: Vec<Span<'static>> = Vec::new();
                            if let Some(ref pfx) = prefix {
                                spans.push(pfx.clone());
                            }
                            spans.push(Span::styled(
                                "  \u{258e}",
                                Style::default()
                                    .fg(crate::ui::theme::green())
                                    .bg(suggestion_bg),
                            ));
                            spans.push(Span::styled(
                                format!("+ {line}"),
                                Style::default()
                                    .fg(crate::ui::theme::palette().suggestion_fg)
                                    .bg(suggestion_bg),
                            ));
                            items.push(ConversationRow::new(Line::from(spans)));
                            media_map.push(None);
                        }
                    }
                }
            }
        }
    };

    let push_markdown_blocks = |text: &str,
                                fg: Color,
                                bg: Option<Color>,
                                width: ConversationMarkdownWidth,
                                prefix: Option<Span<'static>>,
                                style: Option<Style>,
                                items: &mut Vec<ConversationRow>,
                                image_positions: &mut Vec<ImagePlacement>,
                                media_map: &mut Vec<Option<String>>,
                                app: &App| {
        let mut first_section = true;
        for section in app.markdown_sections(text) {
            if section.text.trim().is_empty() {
                continue;
            }
            if !std::mem::take(&mut first_section) {
                let line = Line::from(prefix.clone().into_iter().collect::<Vec<_>>());
                let item = ConversationRow::new(line);
                items.push(if let Some(s) = style {
                    item.style(s)
                } else {
                    item
                });
                media_map.push(None);
            }
            let text = section.text.as_str();
            let row_start = items.len();
            let prefix_width = prefix.as_ref().map(|p| p.width()).unwrap_or(0);
            let max_w = width.max_width(prefix_width);
            let content_width = conversation_markdown_content_width(max_w, prefix_width);
            let mermaid_width = u16::try_from(content_width).unwrap_or(u16::MAX);
            let measured = if markdown_lazy_render {
                app.measured_markdown_block_lines(text, content_width)
            } else {
                None
            };
            let last_measured = if markdown_lazy_render && measured.is_none() {
                app.last_measured_markdown_block_lines(text)
            } else {
                None
            };
            let estimated = if markdown_lazy_render {
                measured.unwrap_or_else(|| {
                    let base = super::markdown::with_mermaid_width(mermaid_width, || {
                        super::markdown::markdown_line_count(text, content_width)
                    });
                    last_measured.map_or(base, |prev| prev.max(base))
                })
            } else {
                0
            };
            let force_measure = markdown_lazy_render
                && measured.is_none()
                && last_measured.is_none()
                && markdown_block_starts_before_viewport_end(
                    row_start,
                    visible_scroll,
                    visible_height,
                )
                && markdown_may_exceed_line_estimate(text);
            if force_measure
                || should_render_markdown_block(
                    markdown_lazy_render,
                    row_start,
                    estimated,
                    visible_scroll,
                    visible_height,
                )
            {
                let blocks = conversation_markdown_blocks(
                    text,
                    fg,
                    bg,
                    app.comments_version(),
                    Some((app.syntax_set(), app.theme())),
                    width,
                    prefix_width,
                );
                push_content_blocks(
                    blocks,
                    items,
                    image_positions,
                    media_map,
                    max_w,
                    prefix.clone(),
                    style,
                    app,
                );
                app.record_markdown_block_lines(
                    text,
                    content_width,
                    items.len().saturating_sub(row_start),
                );
            } else {
                let placeholder_count = estimated.max(1);
                for _ in 0..placeholder_count {
                    let line = if let Some(ref pfx) = prefix {
                        Line::from(vec![pfx.clone()])
                    } else {
                        Line::from("")
                    };
                    let item = ConversationRow::new(line);
                    items.push(if let Some(s) = style {
                        item.style(s)
                    } else {
                        item
                    });
                    media_map.push(None);
                }
            }
            if let Some(key) = section.toggle {
                app.register_markdown_details_rows(row_start..items.len(), key);
            }
        }
    };

    // PR overview and description at the top (clean 1-space inset without double border bar)
    let overview_prefix = Span::raw(" ");
    let mut facet_clicks: Vec<FacetClickSpec> = Vec::new();
    if show_overview
        && let Screen::Review(idx) = app.screen()
        && let Some(pr) = app.pull_requests().get(*idx)
    {
        let overview_start = items.len();
        let meta_lines = conversation_overview_meta_lines(
            pr,
            &overview_prefix,
            !app.local_mode(),
            app.code_owner_groups(),
            (!app.local_mode()).then(|| app.spinner_frame()),
        );
        let (facet_lines, raw_facet_clicks) = conversation_overview_facet_rows(
            pr,
            &overview_prefix,
            body_max_w,
            &OverviewFacetContext {
                is_local: app.local_mode(),
                total_comments: app.total_comment_count(),
                comments_loading: app.is_comments_loading(),
                spinner: app.spinner_frame(),
                commit_count: app.pr_commits().len(),
            },
        );
        let change_rows = if app.is_diff_loading() {
            conversation_change_overview_loading_rows(&overview_prefix, app.spinner_frame())
        } else if !diff_files.is_empty() {
            let overview = app.review_overview();
            conversation_change_overview_rows(
                &overview,
                &overview_prefix,
                body_max_w,
                app.change_map_expanded(),
            )
        } else {
            Vec::new()
        };
        let has_meta = !meta_lines.is_empty() || !facet_lines.is_empty() || !change_rows.is_empty();
        let had_meta_lines = !meta_lines.is_empty() || !facet_lines.is_empty();
        for line in meta_lines {
            items.push(ConversationRow::new(line));
        }
        let facet_base_row = items.len();
        for line in facet_lines {
            items.push(ConversationRow::new(line));
        }
        facet_clicks.extend(
            raw_facet_clicks
                .into_iter()
                .map(|(rel_row, col, w, target)| (facet_base_row + rel_row, col, w, target)),
        );
        if had_meta_lines && !change_rows.is_empty() {
            items.push(ConversationRow::new(Line::raw("")));
        }
        jump_map.resize(items.len(), None);
        for row in change_rows {
            items.push(ConversationRow::new(row.line));
            jump_map.push(row.jump_target);
        }
        let has_summary = app.description_summary_output(pr).is_some();
        if let Some(summary) = app.description_summary_output(pr) {
            if has_meta {
                items.push(ConversationRow::new(Line::raw("")));
            }
            items.push(ConversationRow::new(conversation_section_header(
                &overview_prefix,
                "Summary",
                body_max_w,
            )));
            items.push(ConversationRow::new(Line::raw("")));
            match summary {
                None => items.push(ConversationRow::new(Line::from(vec![
                    overview_prefix.clone(),
                    Span::raw(format!("{} Summarizing Description", app.spinner_frame())),
                ]))),
                Some(Ok(text)) => push_markdown_blocks(
                    text,
                    fg_markdown_body(),
                    None,
                    ConversationMarkdownWidth::Description(body_max_w),
                    Some(overview_prefix.clone()),
                    None,
                    &mut items,
                    &mut image_positions,
                    &mut media_map,
                    app,
                ),
                Some(Err(error)) => items.push(ConversationRow::new(Line::from(vec![
                    overview_prefix.clone(),
                    Span::styled(error, Style::default().fg(crate::ui::theme::red())),
                ]))),
            }
            items.push(ConversationRow::new(Line::raw("")));
            let desc_title = if matches!(summary, Some(Ok(_))) {
                if app.description_body_visible(pr) {
                    format!(
                        "{} Description (zX: close)",
                        crate::ui::icons::group_chevron(false)
                    )
                } else {
                    format!(
                        "{} Description (zx: open)",
                        crate::ui::icons::group_chevron(true)
                    )
                }
            } else {
                "Description".to_string()
            };
            items.push(ConversationRow::new(conversation_section_header(
                &overview_prefix,
                &desc_title,
                body_max_w,
            )));
            if !pr.body.is_empty() && app.description_body_visible(pr) {
                items.push(ConversationRow::new(Line::raw("")));
            }
        }
        if !pr.body.is_empty() && app.description_body_visible(pr) {
            if has_meta && !has_summary {
                items.push(ConversationRow::new(Line::raw("")));
                items.push(ConversationRow::new(conversation_section_header(
                    &overview_prefix,
                    "Description",
                    body_max_w,
                )));
                items.push(ConversationRow::new(Line::raw("")));
            }
            if app.description_source_visible() {
                let max_width = description_markdown_width(body_max_w, overview_prefix.width());
                let content_width =
                    conversation_markdown_content_width(max_width, overview_prefix.width());
                for line in description_source_lines(&pr.body, content_width) {
                    let mut spans = vec![overview_prefix.clone()];
                    spans.extend(line.spans);
                    items.push(ConversationRow::new(Line::from(spans)));
                }
            } else {
                push_markdown_blocks(
                    &pr.body,
                    fg_markdown_body(),
                    None,
                    ConversationMarkdownWidth::Description(body_max_w),
                    Some(overview_prefix.clone()),
                    None,
                    &mut items,
                    &mut image_positions,
                    &mut media_map,
                    app,
                );
            }
        }
        for line in description_reaction_lines(
            &pr.reactions,
            &overview_prefix,
            items.len() > overview_start,
        ) {
            items.push(ConversationRow::new(line));
        }
    }

    let overview_reaction_target = if show_overview {
        match app.screen() {
            Screen::Review(idx) => app
                .pull_requests()
                .get(*idx)
                .map(|pr| ReactionTarget::PullRequest(pr.number)),
            _ => None,
        }
    } else {
        None
    };

    // Sync maps for description lines
    quote_map.resize(items.len(), None);
    reply_map.resize(items.len(), None);
    media_map.resize(items.len(), None);
    reaction_map.resize(items.len(), overview_reaction_target);

    // Timeline entries
    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));

    for entry in timeline.iter().filter(|_| show_activity) {
        match entry {
            TimelineEntry::CommitEvent {
                short_sha,
                author,
                message_headline,
                committed_at,
            } => {
                let dim = Style::default().fg(crate::ui::theme::dark_gray());
                let line = Line::from(vec![
                    Span::styled(format!("  {} ", crate::ui::icons::commit_symbol()), dim),
                    Span::styled(
                        format!("{author} pushed "),
                        Style::default().fg(crate::ui::theme::palette().detail_meta_fg),
                    ),
                    Span::styled(short_sha, Style::default().fg(crate::ui::theme::yellow())),
                    Span::styled(
                        format!(" {message_headline}"),
                        Style::default().fg(crate::ui::theme::palette().detail_meta_fg),
                    ),
                    Span::styled(format!("  {}", format_datetime(committed_at)), dim),
                ]);
                items.push(ConversationRow::new(line));
                items.push(ConversationRow::new(Line::from("")));
                quote_map.resize(items.len(), None);
                reply_map.resize(items.len(), None);
                media_map.resize(items.len(), None);
                reaction_map.resize(items.len(), None);
            }

            TimelineEntry::IssueComment {
                id,
                author,
                body,
                created_at,
                reactions,
                ..
            } => {
                let quote_val = Some((author.clone(), body.clone()));
                let reaction_target = id.map(crate::types::ReactionTarget::IssueComment);
                let header =
                    card_header(author, &format_datetime(created_at), inner.width as usize);
                items.push(
                    ConversationRow::new(header).style(Style::default().bg(bg_card_header())),
                );
                push_markdown_blocks(
                    body,
                    fg_comment_body(),
                    None,
                    ConversationMarkdownWidth::Available(body_max_w),
                    Some(bar.clone()),
                    None,
                    &mut items,
                    &mut image_positions,
                    &mut media_map,
                    app,
                );
                if let Some(line) = format_reactions(reactions) {
                    items.push(ConversationRow::new(
                        Line::from(vec![bar.clone(), Span::raw(" ")]).patch_style(Style::default()),
                    ));
                    items.push(ConversationRow::new(line));
                    media_map.resize(items.len(), None);
                }
                items.push(ConversationRow::new(Line::from("")));
                quote_map.resize(items.len(), quote_val);
                reply_map.resize(items.len(), None);
                media_map.resize(items.len(), None);
                reaction_map.resize(items.len(), reaction_target);
            }

            TimelineEntry::ReviewSummary {
                author,
                body,
                state,
                submitted_at,
                threads,
                ..
            } => {
                let (badge_icon, badge_label, badge_fg, badge_bg) = match state.as_str() {
                    "APPROVED" => (
                        crate::ui::icons::reviewer_state_symbol(
                            crate::types::ReviewerState::Approved,
                        ),
                        " approved ",
                        crate::ui::theme::green(),
                        Some(bg_added()),
                    ),
                    "CHANGES_REQUESTED" => (
                        crate::ui::icons::reviewer_state_symbol(
                            crate::types::ReviewerState::ChangesRequested,
                        ),
                        " changes requested ",
                        crate::ui::theme::red(),
                        Some(bg_removed()),
                    ),
                    "DISMISSED" => (
                        crate::ui::icons::reviewer_state_symbol(
                            crate::types::ReviewerState::Dismissed,
                        ),
                        " dismissed ",
                        crate::ui::theme::dark_gray(),
                        None,
                    ),
                    _ => (
                        crate::ui::icons::reviewer_state_symbol(
                            crate::types::ReviewerState::Commented,
                        ),
                        " review ",
                        crate::ui::theme::yellow(),
                        None,
                    ),
                };

                // Review header with badge
                let badge_style = if let Some(bg) = badge_bg {
                    Style::default().fg(badge_fg).bg(bg)
                } else {
                    Style::default().fg(badge_fg)
                };
                let mut header_spans = vec![
                    Span::styled(
                        format!("  {} ", crate::ui::icons::review_summary_symbol()),
                        Style::default().fg(badge_fg),
                    ),
                    Span::styled(
                        format!("@{author}"),
                        Style::default().fg(fg_comment_header()),
                    ),
                    Span::styled(format!("  {badge_icon}{badge_label}"), badge_style),
                    Span::styled(
                        format!("  {}", format_datetime(submitted_at)),
                        Style::default().fg(crate::ui::theme::palette().detail_divider_fg),
                    ),
                ];
                // Single-line body: inline on header. Multi-line: show below.
                if !body.is_empty() && !body.contains('\n') {
                    let max_preview = body_max_w.saturating_sub(30);
                    header_spans.push(Span::styled(
                        format!("  {}", truncate_str(body, max_preview)),
                        Style::default().fg(crate::ui::theme::palette().detail_meta_fg),
                    ));
                }
                items.push(ConversationRow::new(Line::from(header_spans)));

                if body.contains('\n') {
                    push_markdown_blocks(
                        body,
                        fg_comment_body(),
                        None,
                        ConversationMarkdownWidth::Available(body_max_w),
                        Some(Span::styled("    ", Style::default())),
                        None,
                        &mut items,
                        &mut image_positions,
                        &mut media_map,
                        app,
                    );
                }

                // Quote target for review header/body lines
                let review_quote = if body.is_empty() {
                    None
                } else {
                    Some((author.clone(), body.clone()))
                };
                quote_map.resize(items.len(), review_quote);
                reply_map.resize(items.len(), None);
                media_map.resize(items.len(), None);
                reaction_map.resize(items.len(), None);

                if !threads.is_empty() {
                    items.push(ConversationRow::new(Line::from("")));
                    quote_map.resize(items.len(), None);
                    reply_map.resize(items.len(), None);
                    media_map.resize(items.len(), None);
                    reaction_map.resize(items.len(), None);
                }

                // Each thread as an independent card
                for thread in threads {
                    let resolved_tag = if thread.is_resolved {
                        " [resolved]"
                    } else if thread.is_outdated {
                        " [outdated]"
                    } else {
                        ""
                    };
                    // First comment is the default quote target for thread chrome
                    let thread_quote = thread
                        .comments
                        .first()
                        .map(|c| (c.author.clone(), c.body.clone()));

                    // File path as top border title
                    let line_num = thread
                        .line
                        .or(thread.original_line)
                        .map(|l| format!(":{l}"))
                        .unwrap_or_default();
                    let path_label = format!(" {}{line_num}{resolved_tag} ", thread.path,);
                    let top_border = Line::from(vec![
                        Span::styled("╭ ", Style::default().fg(fg_comment_border())),
                        Span::styled(path_label, Style::default().fg(crate::ui::theme::cyan())),
                    ]);
                    items.push(ConversationRow::new(top_border));

                    // Code context snippet with syntax highlighting (quote style)
                    let snippet = extract_code_context(thread, diff_files, 3);
                    if !snippet.is_empty() {
                        let syntax = find_syntax(&thread.path, app.syntax_set());
                        let quote_bar = Span::styled("▎", Style::default().fg(fg_code_quote_bar()));
                        for (dl, ln_label) in &snippet {
                            use crate::types::DiffLine as DL;
                            let mut spans = vec![quote_bar.clone()];
                            match dl {
                                DL::Context(s) => {
                                    spans.push(Span::styled(
                                        format!("{ln_label} "),
                                        Style::default().fg(fg_line_number()).bg(bg_context()),
                                    ));
                                    spans.push(Span::styled(
                                        "  ",
                                        Style::default().bg(bg_context()),
                                    ));
                                    spans.extend(highlight_context(s, syntax, app));
                                }
                                DL::Added(s) => {
                                    spans.push(Span::styled(
                                        format!("{ln_label} "),
                                        Style::default().fg(fg_line_number()).bg(bg_added()),
                                    ));
                                    spans.push(Span::styled(
                                        "+ ",
                                        Style::default()
                                            .fg(crate::ui::theme::green())
                                            .bg(bg_added()),
                                    ));
                                    spans.extend(highlight_content(
                                        s,
                                        syntax,
                                        app,
                                        Some(bg_added()),
                                    ));
                                }
                                DL::Removed(s) => {
                                    spans.push(Span::styled(
                                        format!("{ln_label} "),
                                        Style::default().fg(fg_line_number()).bg(bg_removed()),
                                    ));
                                    spans.push(Span::styled(
                                        "- ",
                                        Style::default()
                                            .fg(crate::ui::theme::red())
                                            .bg(bg_removed()),
                                    ));
                                    spans.extend(highlight_content(
                                        s,
                                        syntax,
                                        app,
                                        Some(bg_removed()),
                                    ));
                                }
                                DL::Header(s) => {
                                    spans.push(Span::styled(
                                        format!("     {s}"),
                                        Style::default()
                                            .fg(crate::ui::theme::dark_gray())
                                            .bg(bg_hunk_header()),
                                    ));
                                }
                            }
                            items.push(ConversationRow::new(Line::from(spans)));
                        }
                    }
                    // Border + code snippet lines → thread's first comment
                    let thread_reply_id = thread.comments.first().map(|c| c.id);
                    let thread_reaction_target = thread
                        .comments
                        .first()
                        .map(|c| ReactionTarget::ReviewComment(c.id));
                    quote_map.resize(items.len(), thread_quote.clone());
                    reply_map.resize(items.len(), thread_reply_id);
                    media_map.resize(items.len(), None);
                    reaction_map.resize(items.len(), thread_reaction_target.clone());

                    // Comment thread
                    for (ci, comment) in thread.comments.iter().enumerate() {
                        if ci > 0 {
                            items.push(ConversationRow::new(Line::from(Span::styled(
                                "│ ",
                                Style::default().fg(fg_comment_bar()),
                            ))));
                        }
                        let indent = if ci > 0 { "  " } else { "" };
                        let comment_header = Line::from(vec![
                            Span::styled("│ ", Style::default().fg(fg_comment_bar())),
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
                        items.push(ConversationRow::new(comment_header));
                        let body_indent = if ci > 0 { "│   " } else { "│ " };
                        push_markdown_blocks(
                            &comment.body,
                            fg_comment_body(),
                            None,
                            ConversationMarkdownWidth::Available(body_max_w),
                            Some(Span::styled(
                                body_indent,
                                Style::default().fg(fg_comment_bar()),
                            )),
                            None,
                            &mut items,
                            &mut image_positions,
                            &mut media_map,
                            app,
                        );
                        if let Some(reaction_line) = format_reactions(&comment.reactions) {
                            items.push(ConversationRow::new(Line::from(vec![
                                Span::styled(body_indent, Style::default().fg(fg_comment_bar())),
                                Span::raw(" "),
                            ])));
                            items.push(ConversationRow::new(reaction_line));
                            media_map.resize(items.len(), None);
                        }
                        // Each comment's lines → that comment
                        let comment_reply_id = Some(comment.id);
                        let comment_reaction_target =
                            Some(ReactionTarget::ReviewComment(comment.id));
                        quote_map.resize(
                            items.len(),
                            Some((comment.author.clone(), comment.body.clone())),
                        );
                        reply_map.resize(items.len(), comment_reply_id);
                        media_map.resize(items.len(), None);
                        reaction_map.resize(items.len(), comment_reaction_target);
                    }

                    // Bottom border
                    items.push(ConversationRow::new(Line::from(Span::styled(
                        "╰───",
                        Style::default().fg(fg_comment_border()),
                    ))));
                    items.push(ConversationRow::new(Line::from("")));
                    quote_map.resize(items.len(), None);
                    reply_map.resize(items.len(), None);
                    media_map.resize(items.len(), None);
                    reaction_map.resize(items.len(), None);
                }

                // Extra spacing after review group if no threads
                if threads.is_empty() {
                    items.push(ConversationRow::new(Line::from("")));
                    quote_map.resize(items.len(), None);
                    reply_map.resize(items.len(), None);
                    media_map.resize(items.len(), None);
                    reaction_map.resize(items.len(), None);
                }
            }
        }
    }

    // CI status at the bottom
    if show_checks {
        let mut ci_mapping: Vec<Option<usize>> = vec![None; items.len()];
        app.set_ci_success_summary_line(usize::MAX);

        if let Screen::Review(idx) = app.screen()
            && let Some(pr) = app.pull_requests().get(*idx)
        {
            let has_ci = !pr.check_runs.is_empty();
            if has_ci {
                use crate::types::ChecksState;

                let sep = "─".repeat(inner.width.saturating_sub(2) as usize);
                items.push(ConversationRow::new(Line::from(Span::styled(
                    sep,
                    Style::default().fg(crate::ui::theme::dark_gray()),
                ))));
                ci_mapping.push(None);
                items.push(ConversationRow::new(Line::from("")));
                ci_mapping.push(None);

                {
                    let (icon, icon_color) = pr.checks_icon();
                    let summary_label = ci_summary_label(pr);
                    items.push(ConversationRow::new(Line::from(vec![
                        Span::styled(format!("  {icon} "), Style::default().fg(icon_color)),
                        Span::styled(
                            summary_label,
                            Style::default().fg(icon_color).add_modifier(Modifier::BOLD),
                        ),
                    ])));
                    ci_mapping.push(None);
                    items.push(ConversationRow::new(Line::from("")));
                    ci_mapping.push(None);

                    let non_success: Vec<(usize, &crate::types::CheckRun)> = pr
                        .check_runs
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| r.state != ChecksState::Success)
                        .collect();
                    let success: Vec<(usize, &crate::types::CheckRun)> = pr
                        .check_runs
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| r.state == ChecksState::Success)
                        .collect();

                    for &(ri, run) in &non_success {
                        let (run_icon, run_color) = run.status_icon();
                        let duration = ci_run_duration_label(run);
                        let conclusion_hint = match run.conclusion.as_str() {
                            "TIMED_OUT" => " (timed out)",
                            "CANCELLED" => " (cancelled)",
                            "STARTUP_FAILURE" => " (startup failure)",
                            _ => "",
                        };

                        let mut spans = vec![
                            Span::styled(
                                format!("    {run_icon} "),
                                Style::default().fg(run_color),
                            ),
                            Span::styled(&run.name, Style::default().fg(meta_value_fg())),
                        ];
                        if !conclusion_hint.is_empty() {
                            spans.push(Span::styled(conclusion_hint, crate::ui::theme::muted()));
                        }
                        if !duration.is_empty() {
                            spans.push(Span::styled(
                                format!("  {duration}"),
                                Style::default().fg(crate::ui::theme::dark_gray()),
                            ));
                        }
                        items.push(ConversationRow::new(Line::from(spans)));
                        ci_mapping.push(Some(ri));

                        if let Some(line) = run.output_summary.lines().next() {
                            // One-line teaser; full log is one Enter away (opens details_url)
                            let display =
                                super::helpers::truncate_str(line, body_max_w.saturating_sub(8));
                            items.push(ConversationRow::new(Line::from(vec![
                                Span::raw("        "),
                                Span::styled(
                                    display,
                                    Style::default().fg(crate::ui::theme::palette().detail_dim_fg),
                                ),
                            ])));
                            ci_mapping.push(Some(ri));
                        }
                    }

                    if !success.is_empty() {
                        if !non_success.is_empty() {
                            items.push(ConversationRow::new(Line::from("")));
                            ci_mapping.push(None);
                        }

                        let collapsed = app.ci_success_collapsed();
                        let arrow = crate::ui::icons::group_chevron(collapsed);
                        app.set_ci_success_summary_line(items.len());
                        items.push(ConversationRow::new(Line::from(vec![
                            Span::styled(
                                format!("    {arrow} "),
                                Style::default().fg(crate::ui::theme::green()),
                            ),
                            Span::styled(
                                format!("{} passed", success.len()),
                                Style::default().fg(crate::ui::theme::green()),
                            ),
                        ])));
                        ci_mapping.push(None);

                        if !collapsed {
                            for &(ri, run) in &success {
                                let duration = match (&run.started_at, &run.completed_at) {
                                    (Some(s), Some(c)) => super::helpers::format_duration(s, c),
                                    _ => String::new(),
                                };
                                let mut spans = vec![
                                    Span::styled(
                                        format!(
                                            "    {} ",
                                            crate::ui::icons::ci_symbol(
                                                crate::ui::icons::CiIconKind::Success
                                            )
                                        ),
                                        Style::default().fg(crate::ui::theme::green()),
                                    ),
                                    Span::styled(&run.name, Style::default().fg(meta_value_fg())),
                                ];
                                if !duration.is_empty() {
                                    spans.push(Span::styled(
                                        format!("  {duration}"),
                                        Style::default().fg(crate::ui::theme::dark_gray()),
                                    ));
                                }
                                items.push(ConversationRow::new(Line::from(spans)));
                                ci_mapping.push(Some(ri));
                            }
                        }
                    }
                }

                items.push(ConversationRow::new(Line::from("")));
                ci_mapping.push(None);
            }
        }

        app.set_ci_line_to_run(ci_mapping);
    }

    // Sync maps for CI lines and finalize
    quote_map.resize(items.len(), None);
    reply_map.resize(items.len(), None);
    media_map.resize(items.len(), None);
    reaction_map.resize(items.len(), None);
    jump_map.resize(items.len(), None);
    app.set_conv_quote_map(quote_map);
    app.set_conv_reply_map(reply_map);
    app.set_conv_media_map(media_map);
    app.set_conv_image_positions(image_positions.clone());
    app.set_conv_reaction_map(reaction_map);
    app.set_conv_jump_map(jump_map);

    app.set_pr_panel_total_lines(items.len());
    app.set_conversation_row_texts(items.iter().map(ConversationRow::plain_text).collect());

    let total_lines = items.len();
    let max_scroll = total_lines.saturating_sub(visible_height);
    let scroll = app.diff_scroll().min(max_scroll);
    let cursor = app.diff_cursor();

    if focused && let Some(item) = items.get_mut(cursor) {
        item.style = Style::default().bg(cursor_bg());
    }

    let visible_items: Vec<ListItem> = items
        .into_iter()
        .skip(scroll)
        .take(visible_height)
        .map(ConversationRow::into_list_item)
        .collect();

    let list = List::new(visible_items);
    frame.render_widget(list, content_area);
    for (row_idx, col, width, target) in facet_clicks {
        if row_idx >= scroll && row_idx < scroll + visible_height {
            let screen_y = content_area.y + (row_idx - scroll) as u16;
            let col = col as u16;
            if col < content_area.width && width > 0 {
                let clamped_w = (width as u16).min(content_area.width.saturating_sub(col));
                if clamped_w > 0 {
                    app.register_click_region(
                        Rect::new(content_area.x + col, screen_y, clamped_w, 1),
                        target,
                    );
                }
            }
        }
    }
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        area,
        total_lines,
        visible_height,
        scroll,
        focused,
    );

    // Render cached images as overlays on top of the list
    render_image_overlays(frame, app, &image_positions, content_area, scroll);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn description_source_preserves_blank_lines_indentation_and_markdown() {
        let text = "# 日本語\n\n    code  \n\tindent\n| a | b |\n![alt](image.png)";
        let lines = description_source_lines(text, 80);
        let contents = lines.iter().map(Line::to_string).collect::<Vec<_>>();

        assert_eq!(
            contents,
            [
                "# 日本語",
                "",
                "    code  ",
                "    indent",
                "| a | b |",
                "![alt](image.png)"
            ]
        );
        assert_eq!(description_source_lines("", 80).len(), 0);
        let wrapped = description_source_lines("**日本語**", 4);
        assert!(wrapped.iter().all(|line| line.width() <= 4));
        assert_eq!(
            wrapped.iter().map(Line::to_string).collect::<String>(),
            "**日本語**"
        );
    }

    #[test]
    fn pr_description_uses_the_shared_markdown_width_limit() {
        assert_eq!(description_markdown_width(220, 2), 162);
        assert_eq!(description_markdown_width(120, 2), 120);
    }

    #[test]
    fn pr_description_mermaid_uses_the_content_width() {
        use ratatui::{Terminal, backend::TestBackend};

        let label = "x".repeat(70);
        let markdown = format!(
            "```mermaid\nflowchart TB\n  subgraph One\n    A[\"{label}\"]\n  end\n  subgraph Two\n    B[\"{label}\"]\n  end\n  One ~~~ Two\n```"
        );
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = markdown;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(220, 40)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();
        let texts = (0..40)
            .map(|y| {
                (0..220)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        let one_row = texts.iter().position(|line| line.contains("One"));
        let two_row = texts.iter().position(|line| line.contains("Two"));

        assert_eq!(
            one_row.zip(two_row).map(|(one, two)| two > one),
            Some(true),
            "expected vertically stacked subgraphs, got: {texts:?}"
        );
    }

    #[test]
    fn description_html_table_shows_columns_without_duplicate_image_labels() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = r#"<table>
<tr><th>Before</th><th>After</th></tr>
<tr><td colspan="2">Street view</td></tr>
<tr><td><img src="https://example.com/before.png" alt="Before image"></td><td><img src="https://example.com/after.png" alt="After image"></td></tr>
</table>"#.into();
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(100, 50)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();
        let rows: Vec<String> = (0..50)
            .map(|y| {
                (0..100)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect();
        assert!(
            rows.iter()
                .any(|row| row.contains("Before") && row.contains("After")),
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.contains("Street view")),
            "{rows:?}"
        );
        assert!(
            !rows
                .iter()
                .any(|row| row.contains("[zi: zoom]") || row.contains("[Z: zoom]")),
            "{rows:?}"
        );
    }

    #[test]
    fn description_markdown_table_with_html_img_places_images_inside_cells() {
        use ratatui::{Terminal, backend::TestBackend};

        let urls = [
            "https://github.com/user-attachments/assets/11111111-1111-1111-1111-111111111111",
            "https://github.com/user-attachments/assets/22222222-2222-2222-2222-222222222222",
            "https://github.com/user-attachments/assets/33333333-3333-3333-3333-333333333333",
            "https://github.com/user-attachments/assets/44444444-4444-4444-4444-444444444444",
        ];
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = format!(
            "| | Before | After |\n\
             | --- | --- | --- |\n\
             | 登録 | <img width=\"800\" height=\"600\" alt=\"before\" src=\"{}\" /> | <img width=\"800\" height=\"600\" alt=\"after\" src=\"{}\" /> |\n\
             | 編集 | <img width=\"800\" height=\"600\" alt=\"before\" src=\"{}\" /> | <img width=\"800\" height=\"600\" alt=\"after\" src=\"{}\" /> |",
            urls[0], urls[1], urls[2], urls[3]
        );
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut picker = Picker::from_fontsize((8, 16));
        picker.set_protocol_type(ProtocolType::Halfblocks);
        app.set_image_picker(picker);
        for url in urls {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(400, 300)),
            ));
        }
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(100, 60)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let placements = app.conv_image_positions();
        assert_eq!(placements.len(), 4, "{placements:?}");
        assert_eq!(placements[0].row, placements[1].row);
        assert_eq!(placements[2].row, placements[3].row);
        assert!(placements[0].row < placements[2].row);
        assert!(placements[0].column > 1);
        assert!(placements[0].column + placements[0].width < placements[1].column);
        assert_eq!(placements[0].column, placements[2].column);
        assert_eq!(placements[1].column, placements[3].column);

        let rows: Vec<String> = (0..60)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0u16;
                while x < 100 {
                    let symbol = terminal.backend().buffer().cell((x, y)).unwrap().symbol();
                    line.push_str(symbol);
                    x += u16::try_from(unicode_width::UnicodeWidthStr::width(symbol).max(1))
                        .unwrap_or(1);
                }
                line
            })
            .collect();
        let header_y = rows
            .iter()
            .position(|row| row.contains("Before") && row.contains("After"))
            .expect("table header should be rendered");
        let create_y = rows
            .iter()
            .position(|row| row.contains("登録"))
            .expect("first data row should be rendered");
        let edit_y = rows
            .iter()
            .position(|row| row.contains("編集"))
            .expect("second data row should be rendered");
        assert!(header_y < create_y);
        assert!(create_y < edit_y);
        // `draw_conversation` has a 1-row top panel border, so item row `r` is at `y = r + 1`.
        assert_eq!(placements[0].row + 1, create_y);
        assert_eq!(placements[2].row + 1, edit_y);
    }

    #[test]
    fn image_overlay_hint_shows_zi_zoom_shortcut() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_pr_for_test(crate::types::PullRequest::for_test("owner", "repo", 1));
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(app.diff_focus(), DiffFocus::DiffContent);

        let mut picker = Picker::from_fontsize((8, 16));
        picker.set_protocol_type(ProtocolType::Halfblocks);
        app.set_image_picker(picker);

        let url = "https://example.com/image.png".to_string();
        app.set_conv_media_map(vec![Some(url.clone())]);
        app.request_image_fetch(&url);
        *app.image_cache().borrow_mut().get_mut(&url).unwrap() = ImageState::Loaded(Box::new(
            crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(80, 40)),
        ));

        for (column, expected) in [(0, " zi: zoom "), (4, " ←/→: select  zi: zoom ")] {
            let placement = ImagePlacement {
                row: 0,
                column,
                width: 40,
                height: 4,
                url: url.clone(),
            };
            let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
            terminal
                .draw(|frame| {
                    render_image_overlays(
                        frame,
                        &app,
                        std::slice::from_ref(&placement),
                        Rect::new(0, 0, 60, 10),
                        0,
                    )
                })
                .unwrap();
            let top_row: String = (0..60)
                .map(|x| terminal.backend().buffer().cell((x, 0)).unwrap().symbol())
                .collect();
            assert!(
                top_row.contains(expected),
                "column={column}: expected {expected:?} in {top_row:?}"
            );
            assert!(
                !top_row.contains("Z: zoom"),
                "column={column}: stale Z: zoom hint in {top_row:?}"
            );
        }
    }

    #[test]
    fn a_retried_image_keeps_the_row_it_already_has() {
        assert_eq!(
            image_slot_rows(Some(&ImageState::Loading { attempts: 0 })),
            1
        );
        assert_eq!(
            image_slot_rows(Some(&ImageState::Failed { retry_after: 40 })),
            1
        );
        assert_eq!(
            image_slot_rows(Some(&ImageState::Loading { attempts: 1 })),
            1
        );
        assert_eq!(image_slot_rows(Some(&ImageState::Video)), 1);
        assert_eq!(image_slot_rows(None), 1);
    }

    #[test]
    fn a_small_loaded_kitty_image_uses_its_fitted_height() {
        let mut picker = Picker::from_fontsize((8, 16));
        picker.set_protocol_type(ProtocolType::Kitty);
        let mut loaded = crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(80, 20));

        assert_eq!(loaded_image_slot_rows(&mut loaded, 100, &picker), 1);
    }

    #[test]
    fn a_small_loaded_halfblock_image_uses_its_fitted_height() {
        let mut picker = Picker::from_fontsize((8, 16));
        picker.set_protocol_type(ProtocolType::Halfblocks);
        let mut loaded = crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(80, 20));

        assert_eq!(loaded_image_slot_rows(&mut loaded, 100, &picker), 2);
    }

    #[test]
    fn a_large_loaded_image_keeps_the_slot_height_cap() {
        let mut picker = Picker::from_fontsize((8, 16));
        picker.set_protocol_type(ProtocolType::Kitty);
        let mut loaded = crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(1280, 720));

        assert_eq!(
            loaded_image_slot_rows(&mut loaded, 100, &picker),
            IMAGE_HEIGHT as usize
        );
    }

    #[test]
    fn a_kitty_image_settles_after_its_send_budget_at_any_slot_width() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut picker = Picker::from_fontsize((8, 16));
        picker.set_protocol_type(ProtocolType::Kitty);
        app.set_image_picker(picker);
        let url = "https://example.com/image.png".to_string();
        for (image_width, image_height) in [(420, 640), (1280, 720), (390, 844), (80, 20)] {
            for width in [15, 16, 33, 60, 100] {
                app.request_image_fetch(&url);
                *app.image_cache().borrow_mut().get_mut(&url).unwrap() =
                    ImageState::Loaded(Box::new(crate::app::LoadedImage::new(
                        image::DynamicImage::new_rgba8(image_width, image_height),
                    )));
                let mut terminal = Terminal::new(TestBackend::new(width, 40)).unwrap();
                for _ in 0..40 {
                    let height = image_slot_rows_for_state(
                        app.image_cache().borrow_mut().get_mut(&url),
                        width,
                        app.image_picker_ref(),
                    );
                    let placement = ImagePlacement {
                        row: 0,
                        column: 0,
                        width: usize::from(width),
                        height,
                        url: url.clone(),
                    };
                    terminal
                        .draw(|frame| {
                            render_image_overlays(
                                frame,
                                &app,
                                std::slice::from_ref(&placement),
                                Rect::new(0, 0, width, 40),
                                0,
                            )
                        })
                        .unwrap();
                }
                let mut cache = app.image_cache().borrow_mut();
                let Some(ImageState::Loaded(loaded)) = cache.get_mut(&url) else {
                    unreachable!()
                };
                assert_eq!(
                    loaded.kitty_send_state().map(|(sends_left, _)| sends_left),
                    Some(0),
                    "{image_width}x{image_height} in {width} columns keeps transmitting"
                );
            }
        }
    }

    #[test]
    fn markdown_block_intersects_visible_range() {
        assert!(should_render_markdown_block(true, 100, 8, 96, 20));
    }

    #[test]
    fn markdown_block_skips_far_offscreen_range() {
        assert!(!should_render_markdown_block(true, 600, 20, 10, 30));
    }

    #[test]
    fn markdown_block_always_renders_when_lazy_disabled() {
        assert!(should_render_markdown_block(false, 600, 20, 10, 30));
    }

    #[test]
    fn format_reactions_empty() {
        let reactions = HashMap::new();
        assert!(format_reactions(&reactions).is_none());
    }

    #[test]
    fn format_reactions_single() {
        let mut reactions = HashMap::new();
        reactions.insert("+1".to_string(), 3);
        let line = format_reactions(&reactions).unwrap();
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("\u{1f44d}3"));
    }

    #[test]
    fn format_reactions_multiple_ordered() {
        let mut reactions = HashMap::new();
        reactions.insert("heart".to_string(), 1);
        reactions.insert("+1".to_string(), 5);
        reactions.insert("eyes".to_string(), 2);
        let line = format_reactions(&reactions).unwrap();
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        // +1 should come before heart and eyes based on REACTION_EMOJI order
        let pos_thumbs = text.find('\u{1f44d}').unwrap();
        let pos_heart = text.find('\u{2764}').unwrap();
        let pos_eyes = text.find('\u{1f440}').unwrap();
        assert!(pos_thumbs < pos_heart);
        assert!(pos_heart < pos_eyes);
    }

    #[test]
    fn conversation_overview_meta_lines_align_labeled_rows() {
        let pr = crate::types::PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 1,
            title: "title".to_string(),
            body: String::new(),
            author: "author".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: String::new(),
            updated_at: String::new(),
            closed_at: None,
            checks_state: crate::types::ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: vec![crate::types::PrLabel {
                name: "bug".to_string(),
                color: Some((228, 104, 118)),
            }],
            review_state: crate::types::ReviewState::Other,
            draft: false,
            reviewers: vec![
                crate::types::ReviewerInfo {
                    login: "alice".to_string(),
                    state: crate::types::ReviewerState::Approved,
                    is_bot: false,
                    is_team: false,
                },
                crate::types::ReviewerInfo {
                    login: "copilot".to_string(),
                    state: crate::types::ReviewerState::Commented,
                    is_bot: true,
                    is_team: false,
                },
                crate::types::ReviewerInfo {
                    login: "backend".to_string(),
                    state: crate::types::ReviewerState::Pending,
                    is_bot: false,
                    is_team: false,
                },
                crate::types::ReviewerInfo {
                    login: "bob".to_string(),
                    state: crate::types::ReviewerState::ChangesRequested,
                    is_bot: false,
                    is_team: false,
                },
            ],
            check_runs: Vec::new(),
            head_ref_name: "feature/meta".to_string(),
            head_oid: String::new(),
            base_ref_name: "main".to_string(),
            stacked_base_ref_name: String::new(),
            stack_number: None,
            stack_size: None,
            stack_position: None,
            additions: 0,
            deletions: 0,
            changed_files: 0,
            directly_requested: false,
            assignees: Vec::new(),
            conflicting: false,
            review_decision: Some("CHANGES_REQUESTED".to_string()),
            merge_state_status: None,
            comment_count: 0,
            commit_count: 0,
            review_thread_count: 0,
            unresolved_review_thread_count: 0,
            unresolved_threads_hydrated: false,
            merge_queue_position: None,
            merge_queue_state: None,
            auto_merge_enabled: false,
            required_approving_review_count: 2,
            requires_code_owner_reviews: true,
            reactions: Default::default(),
        };

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), true, None, Some("⠋"));
        let text: Vec<String> = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        assert_eq!(
            text[0],
            "│ Status    ⠋ checks · ✗ changes requested 1 · ⠋ threads · ? merge status  → address feedback"
        );
        assert_eq!(text[1], "│ Branch    main ← feature/meta");
        assert_eq!(text[2], "│ Reviewers ✓ alice ○ backend ✗ bob (1/2)");
        assert_eq!(text[3], "│ Owners    ⠋ loading...");
        assert_eq!(text[4], "│ Labels    [bug]");

        assert_eq!(
            lines[1].spans.last().unwrap().style.fg,
            Some(meta_value_fg())
        );
        assert_eq!(
            lines[4].spans.last().unwrap().style.fg,
            Some(crate::ui::label_color(crate::ui::theme::red()))
        );
        assert_eq!(
            lines[2].spans.last().unwrap().style.fg,
            Some(crate::ui::theme::dark_gray())
        );
        assert!(lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "✗ changes requested 1"
                && span.style.fg == Some(crate::ui::theme::red())
        }));
        assert!(lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "address feedback"
                && span.style.fg == Some(crate::ui::theme::cyan())
        }));

        let reviewer_colors: Vec<_> = lines[2]
            .spans
            .iter()
            .skip(2)
            .take(3)
            .map(|span| span.style.fg)
            .collect();
        assert_eq!(
            reviewer_colors,
            vec![
                Some(crate::ui::theme::green()),
                Some(crate::ui::theme::yellow()),
                Some(crate::ui::theme::red()),
            ]
        );
    }

    #[test]
    fn description_reaction_lines_follow_the_card_bar() {
        let card_bar = Span::raw("│ ");
        assert!(description_reaction_lines(&HashMap::new(), &card_bar, true).is_empty());

        let reactions = HashMap::from([("+1".to_string(), 2), ("eyes".to_string(), 1)]);
        let text = |after_content| -> Vec<String> {
            description_reaction_lines(&reactions, &card_bar, after_content)
                .iter()
                .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
                .collect()
        };

        assert_eq!(
            text(true),
            vec!["│ ".to_string(), "│ \u{1f44d}2 \u{1f440}1".to_string()]
        );
        assert_eq!(text(false), vec!["│ \u{1f44d}2 \u{1f440}1".to_string()]);
    }

    #[test]
    fn conversation_overview_meta_lines_folds_stack_position_into_branch_row() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 1);
        pr.head_ref_name = "feature/child".to_string();
        pr.base_ref_name = "feature/parent".to_string();
        pr.stack_number = Some(42);
        pr.stack_size = Some(3);
        pr.stack_position = Some(2);

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), false, None, None);
        let text: Vec<String> = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        assert_eq!(
            text,
            vec!["│ Branch    feature/parent ← feature/child  ·  stack 2/3"]
        );
    }

    #[test]
    fn conversation_overview_meta_lines_omits_stack_when_size_is_missing() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 1);
        pr.head_ref_name = "feature/child".to_string();
        pr.stack_position = Some(2);
        pr.stack_size = None;

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), false, None, None);
        assert_eq!(meta_text(&lines), vec!["│ Branch    feature/child"]);
    }

    #[test]
    fn conversation_overview_shows_colored_failing_check_counts_before_the_description() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.head_ref_name = "feature/checks".to_string();
        pr.status_hydrated = true;
        pr.checks_state = crate::types::ChecksState::Failure;
        pr.check_runs = vec![
            crate::types::CheckRun {
                name: "test".to_string(),
                state: crate::types::ChecksState::Failure,
                status: String::new(),
                details_url: String::new(),
                conclusion: "FAILURE".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
            crate::types::CheckRun {
                name: "lint".to_string(),
                state: crate::types::ChecksState::Success,
                status: String::new(),
                details_url: String::new(),
                conclusion: "SUCCESS".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
        ];
        pr.unresolved_threads_hydrated = true;
        pr.merge_state_status = Some("CLEAN".to_string());
        pr.review_decision = Some("APPROVED".to_string());

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), true, None, None);
        let text = meta_text(&lines);

        assert_eq!(text[0], "│ Status    ✗ 1/2 checks  → fix checks");
        assert_eq!(text[1], "│ Branch    feature/checks");
        assert!(lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "✗ 1/2 checks"
                && span.style.fg == Some(crate::ui::theme::red())
                && span.style.add_modifier.contains(Modifier::BOLD)
        }));
    }

    #[test]
    fn conversation_overview_distinguishes_pending_only_checks_from_running_checks() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.head_ref_name = "feature/checks".to_string();
        pr.status_hydrated = true;
        pr.checks_state = crate::types::ChecksState::Pending;
        pr.check_runs = vec![
            crate::types::CheckRun {
                name: "lint".to_string(),
                state: crate::types::ChecksState::Success,
                status: "COMPLETED".to_string(),
                details_url: String::new(),
                conclusion: "SUCCESS".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
            crate::types::CheckRun {
                name: "deploy-approval".to_string(),
                state: crate::types::ChecksState::Pending,
                status: "WAITING".to_string(),
                details_url: String::new(),
                conclusion: String::new(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
        ];
        pr.unresolved_threads_hydrated = true;
        pr.merge_state_status = Some("BLOCKED".to_string());
        pr.review_decision = Some("APPROVED".to_string());

        let pending_lines =
            conversation_overview_meta_lines(&pr, &Span::raw("│ "), true, None, None);
        assert!(pending_lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "‖ 1/2 pending"
                && span.style.fg == Some(crate::ui::theme::blue())
        }));

        let nerd_lines = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let mut nerd_pr = pr.clone();
            nerd_pr.unresolved_review_thread_count = 2;
            conversation_overview_meta_lines(&nerd_pr, &Span::raw("│ "), true, None, None)
        });
        assert!(nerd_lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "\u{ead1} 1/2 pending"
                && span.style.fg == Some(crate::ui::theme::blue())
        }));
        assert!(
            nerd_lines[0]
                .spans
                .iter()
                .any(|span| { span.content.as_ref() == "\u{ec0a} 2 unresolved" })
        );
        let nerd_ready = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let mut ready_pr = pr.clone();
            ready_pr.checks_state = crate::types::ChecksState::Success;
            ready_pr.merge_state_status = Some("CLEAN".to_string());
            ready_pr.check_runs.clear();
            conversation_overview_meta_lines(&ready_pr, &Span::raw("│ "), true, None, None)
        });
        assert!(
            nerd_ready[0]
                .spans
                .iter()
                .any(|span| { span.content.as_ref() == "\u{eab2} ready to merge" })
        );
        let nerd_merged = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let mut merged_pr = pr.clone();
            merged_pr.state = crate::types::PrState::Merged;
            conversation_overview_meta_lines(&merged_pr, &Span::raw("│ "), true, None, None)
        });
        assert!(
            nerd_merged[0]
                .spans
                .iter()
                .any(|span| { span.content.as_ref() == "\u{eafe} merged" })
        );

        pr.check_runs.push(crate::types::CheckRun {
            name: "test".to_string(),
            state: crate::types::ChecksState::Pending,
            status: "IN_PROGRESS".to_string(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: Some("2026-07-21T10:00:00Z".to_string()),
            completed_at: None,
            output_summary: String::new(),
        });
        let running_lines =
            conversation_overview_meta_lines(&pr, &Span::raw("│ "), true, None, None);
        assert!(running_lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "○ 2/3 checks"
                && span.style.fg == Some(crate::ui::theme::yellow())
        }));

        assert_eq!(ci_summary_label(&pr), "Checks in progress");
        assert_eq!(ci_run_duration_label(&pr.check_runs[1]), "(waiting)");
        assert_eq!(ci_run_duration_label(&pr.check_runs[2]), "(running)");

        pr.check_runs.pop();
        assert_eq!(ci_summary_label(&pr), "Checks pending");
    }

    #[test]
    fn conversation_overview_hides_readiness_when_the_caller_asks() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.head_ref_name = "local".to_string();
        pr.status_hydrated = true;
        pr.checks_state = crate::types::ChecksState::Failure;

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), false, None, None);
        assert!(lines.iter().all(|line| {
            line.spans
                .iter()
                .all(|span| !span.content.as_ref().contains("Status"))
        }));
    }

    fn meta_text(lines: &[Line<'static>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    fn owner_group(owners: &[&str], approved: bool) -> rui_core::codeowners::OwnerGroup {
        rui_core::codeowners::OwnerGroup {
            owners: owners.iter().map(|owner| owner.to_string()).collect(),
            approved,
        }
    }

    fn review_rows(groups: Option<&[rui_core::codeowners::OwnerGroup]>) -> Vec<Line<'static>> {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.required_approving_review_count = 1;
        pr.requires_code_owner_reviews = true;
        conversation_overview_meta_lines(&pr, &Span::raw("│ "), false, groups, Some("⠋"))
    }

    #[test]
    fn owners_row_marks_each_group_like_the_reviewers_row() {
        let groups = vec![
            owner_group(&["org/infra", "org/web"], false),
            owner_group(&["org/mobile"], false),
            owner_group(&["org/backend"], true),
        ];
        let lines = review_rows(Some(&groups));

        assert_eq!(
            meta_text(&lines),
            vec![
                "│ Reviewers 0/1 required",
                "│ Owners    ✓ backend ○ mobile ○ infra/web ",
            ]
        );
        let colors: Vec<_> = lines[1]
            .spans
            .iter()
            .skip(2)
            .map(|span| span.style.fg)
            .collect();
        assert_eq!(
            colors,
            vec![
                Some(crate::ui::theme::green()),
                Some(crate::ui::theme::yellow()),
                Some(crate::ui::theme::yellow()),
            ]
        );
    }

    #[test]
    fn owners_row_shows_none_when_required_and_no_changed_file_has_an_owner() {
        assert_eq!(
            meta_text(&review_rows(Some(&[]))),
            vec!["│ Reviewers 0/1 required", "│ Owners    none"]
        );
    }

    #[test]
    fn owners_row_is_shown_by_default_while_code_owners_are_loading() {
        assert_eq!(
            meta_text(&review_rows(None)),
            vec!["│ Reviewers 0/1 required", "│ Owners    ⠋ loading..."]
        );
    }

    #[test]
    fn change_overview_lines_render_change_map_tree_ratio_bar_and_footer() {
        let overview = crate::review_overview::ReviewOverview {
            substantive_files: 20,
            mechanical_files: 0,
            low_signal_files: 0,
            generated_files: 7,
            renames: vec![("load_config".into(), "read_config".into())],
            key_symbols: Vec::new(),
            total_key_symbols: 25,
            clusters: vec![vec![0, 1, 2]],
            shared_root_prefix: Some("services/acme/catalog/internal".into()),
            packages: vec![
                crate::review_overview::ChangeMapPackage {
                    package: "domain/item".into(),
                    lead_file_index: 0,
                    lead_file_name: "update_item.go".into(),
                    other_file_count: 0,
                    first_other_file_index: None,
                    added: 142,
                    removed: 18,
                    symbols: vec![
                        crate::review_overview::OverviewSymbol {
                            file_index: 0,
                            diff_idx: 3,
                            kind: "func",
                            name: "UpdateItem".into(),
                            signature: "func UpdateItem()".into(),
                            path: "services/acme/catalog/internal/domain/item/update_item.go"
                                .into(),
                            fan_in: 9,
                        },
                        crate::review_overview::OverviewSymbol {
                            file_index: 0,
                            diff_idx: 12,
                            kind: "type",
                            name: "ItemUpdater".into(),
                            signature: "type ItemUpdater interface{}".into(),
                            path: "services/acme/catalog/internal/domain/item/update_item.go"
                                .into(),
                            fan_in: 1,
                        },
                    ],
                    uses_packages: vec![],
                    used_by_packages: vec!["handler/grpc".into()],
                    moved_with_packages: vec![],
                },
                crate::review_overview::ChangeMapPackage {
                    package: "handler/grpc".into(),
                    lead_file_index: 1,
                    lead_file_name: "item_v1_update.go".into(),
                    other_file_count: 2,
                    first_other_file_index: Some(2),
                    added: 96,
                    removed: 4,
                    symbols: vec![crate::review_overview::OverviewSymbol {
                        file_index: 1,
                        diff_idx: 5,
                        kind: "func",
                        name: "HandleUpdate".into(),
                        signature: "func HandleUpdate()".into(),
                        path: "services/acme/catalog/internal/handler/grpc/item_v1_update.go"
                            .into(),
                        fan_in: 8,
                    }],
                    uses_packages: vec!["domain/item".into()],
                    used_by_packages: vec![],
                    moved_with_packages: vec![],
                },
            ],
            total_packages: 3,
            linked_file_count: 10,
        };

        // Loading state occupies exactly 1 row so layout never shifts once diff finishes.
        let loading_rows = conversation_change_overview_loading_rows(&Span::raw("│ "), "⠋");
        assert_eq!(loading_rows.len(), 1);
        assert_eq!(
            meta_text(&[loading_rows[0].line.clone()])[0],
            "│ ▸ Change Map  ⠋ loading..."
        );
        assert_eq!(loading_rows[0].jump_target, None);

        // Collapsed state (default) occupies the same 1 row and toggles on Enter.
        let collapsed_rows =
            conversation_change_overview_rows(&overview, &Span::raw("│ "), 96, false);
        assert_eq!(collapsed_rows.len(), 1);
        let collapsed_text = meta_text(&[collapsed_rows[0].line.clone()]);
        assert!(collapsed_text[0].contains("▸ Change Map"));
        assert!(collapsed_text[0].contains('━') && collapsed_text[0].contains('─'));
        assert!(!collapsed_text[0].contains('█') && !collapsed_text[0].contains('░'));
        assert!(collapsed_text[0].contains("20 core") && collapsed_text[0].contains("7 gen"));
        assert!(collapsed_text[0].contains("(Enter)"));
        assert_eq!(
            collapsed_rows[0].jump_target,
            Some(crate::app::ConversationJumpTarget::ToggleChangeMap)
        );

        // Expanded state renders the full tree with toggle on header and jump targets on rows.
        let rows = conversation_change_overview_rows(&overview, &Span::raw("│ "), 96, true);
        let lines: Vec<Line<'static>> = rows.iter().map(|row| row.line.clone()).collect();
        let rendered = meta_text(&lines);
        assert!(rendered[0].contains("▾ Change Map"));
        assert!(rendered[0].contains('━') && rendered[0].contains('─'));
        assert!(!rendered[0].contains('█') && !rendered[0].contains('░'));
        assert!(rendered[0].contains("20 core") && rendered[0].contains("7 gen"));
        assert!(rendered[0].contains("root: services/acme/catalog/internal/"));
        let narrow_rows = conversation_change_overview_rows(&overview, &Span::raw("│ "), 80, true);
        let narrow_header = meta_text(&[narrow_rows[0].line.clone()]);
        assert!(narrow_header[0].contains("root: services/…/internal/"));
        assert_eq!(
            rows[0].jump_target,
            Some(crate::app::ConversationJumpTarget::ToggleChangeMap)
        );
        assert!(
            rendered[1].contains("Reading order: base → caller")
                && rendered[1].contains("Enter: jump")
        );
        assert!(
            rendered
                .iter()
                .any(|row| row.contains("load_config → read_config"))
        );
        assert!(rendered.iter().any(|row| {
            row.contains("1. domain/item/")
                && row.contains("update_item.go")
                && row.contains("+142 -18")
                && row.contains("used by handler/grpc")
                && !row.contains("← used by")
        }));
        assert!(rendered.iter().any(|row| {
            row.contains("2. handler/grpc/")
                && row.contains("item_v1_update.go")
                && row.contains("uses domain/item")
        }));
        assert!(rendered.iter().any(|row| {
            row.contains("├─ func UpdateItem") && row.contains("9 refs") && !row.contains("←9")
        }));
        assert!(rendered.iter().any(|row| {
            row.contains("└─ type ItemUpdater") && row.contains("1 ref") && !row.contains("1 refs")
        }));
        assert!(rendered.iter().any(|row| row.contains("└─ +2 other files")));
        let footer = rendered.last().unwrap();
        assert!(footer.contains("+22 symbols (gs outline)"));
        assert!(footer.contains("+1 more package"));
        assert!(footer.contains("10 linked files across 3 packages"));

        // Verify jump targets on package, symbol, other-files, and footer rows.
        let pkg1_idx = rendered
            .iter()
            .position(|row| row.contains("1. domain/item/"))
            .unwrap();
        assert_eq!(
            rows[pkg1_idx].jump_target,
            Some(crate::app::ConversationJumpTarget::File(0))
        );
        let sym_idx = rendered
            .iter()
            .position(|row| row.contains("func UpdateItem"))
            .unwrap();
        assert_eq!(
            rows[sym_idx].jump_target,
            Some(crate::app::ConversationJumpTarget::Symbol {
                file_index: 0,
                diff_idx: 3,
                name: "UpdateItem".into(),
            })
        );
        let other_idx = rendered
            .iter()
            .position(|row| row.contains("+2 other files"))
            .unwrap();
        assert_eq!(
            rows[other_idx].jump_target,
            Some(crate::app::ConversationJumpTarget::File(2))
        );
        assert_eq!(
            rows.last().unwrap().jump_target,
            Some(crate::app::ConversationJumpTarget::SymbolOutline)
        );
    }

    #[test]
    fn change_overview_rows_stay_single_non_expandable_line_when_no_structural_signal() {
        let overview = crate::review_overview::ReviewOverview {
            substantive_files: 1,
            ..Default::default()
        };
        let rows = conversation_change_overview_rows(&overview, &Span::raw("│ "), 80, false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].jump_target, None);
        let text = meta_text(&[rows[0].line.clone()]);
        assert!(text[0].contains("Change Map") && text[0].contains("1 core"));
        assert!(!text[0].contains("(Enter)"));
    }

    #[test]
    fn change_ratio_bar_uses_slim_lines_matching_progress_bar_style() {
        let spans = change_ratio_bar_spans(1, 0, 0, 2, 8);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "━━━─────");
        assert_eq!(spans[0].style.fg, Some(crate::ui::theme::green()));
        assert_eq!(spans[1].style.fg, Some(crate::ui::theme::border()));

        let all_buckets = change_ratio_bar_spans(10, 4, 2, 4, 8);
        let all_text: String = all_buckets.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(all_text, "━━━━━───");
        assert_eq!(all_buckets.len(), 4);
        assert_eq!(all_buckets[0].style.fg, Some(crate::ui::theme::green()));
        assert_eq!(all_buckets[1].style.fg, Some(crate::ui::theme::cyan()));
        assert_eq!(all_buckets[2].style.fg, Some(crate::ui::theme::dark_gray()));
        assert_eq!(all_buckets[3].style.fg, Some(crate::ui::theme::border()));
    }

    #[test]
    fn conversation_section_header_fills_available_width_with_rule() {
        let header = conversation_section_header(&Span::raw(" "), "Description", 30);
        let text: String = header.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.starts_with(" ── Description ──"), "{text:?}");
        assert_eq!(super::super::helpers::display_width(&text), 30);
        assert_eq!(
            header.spans[2].style.fg,
            Some(crate::ui::theme::tree_group()),
            "section divider label should stay quieter than description content"
        );
    }

    #[test]
    fn description_header_leaves_a_blank_line_before_markdown_heading() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.head_ref_name = "feat/demo".to_string();
        pull_request.body = "## What\n\nDetails here".to_string();
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..20)
            .map(|y| {
                (0..80)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect();
        let desc_row = rows
            .iter()
            .position(|line| line.contains("── Description"))
            .expect("Description header should render");
        let what_row = rows
            .iter()
            .position(|line| line.contains("What"))
            .expect("What heading should render");
        assert!(
            what_row >= desc_row + 2,
            "expected a blank line between Description header (row {desc_row}) and What (row {what_row}):\n{}",
            rows.join("\n")
        );
        let what_col = rows[what_row].find("What").unwrap() as u16;
        assert_eq!(
            buf.cell((what_col, what_row as u16)).unwrap().fg,
            crate::ui::theme::yellow()
        );
    }

    #[test]
    fn pr_description_uses_white_body_color() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = "Description body line".to_string();
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let (row, col) = (0..20)
            .find_map(|y| {
                let line = (0..80)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>();
                line.find("Description body line").map(|x| (y, x as u16))
            })
            .expect("description body should be rendered");

        assert_eq!(buf.cell((col, row)).unwrap().fg, crate::ui::theme::white());

        let source_lines = description_source_lines("Description source line", 80);
        assert_eq!(
            source_lines[0].spans[0].style.fg,
            Some(crate::ui::theme::white())
        );
    }

    #[test]
    fn overview_renders_title_and_clickable_pr_facet_views_row() {
        use crate::app::screen_links::ClickTarget;
        use ratatui::{Terminal, backend::TestBackend};

        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 3;
        pr.body = "PR overview body".to_string();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pr);
        app.set_timeline_for_test(vec![crate::types::TimelineEntry::CommitEvent {
            short_sha: "abc1234".to_string(),
            author: "alice".to_string(),
            message_headline: "init".to_string(),
            committed_at: "2026-01-01T00:00:00Z".to_string(),
        }]);

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..20)
            .map(|y| {
                (0..100)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect();
        assert!(rows[0].contains("Overview"), "{}", rows[0]);
        let (views_row, views_text) = rows
            .iter()
            .enumerate()
            .find(|(_, line)| line.contains("Views"))
            .expect("Views facet row in Overview");
        assert!(views_text.contains("vc Checks ✓"), "{views_text}");
        assert!(views_text.contains("vt Comments ● 3"), "{views_text}");
        assert!(!views_text.contains("gl Activity"), "{views_text}");
        assert!(views_text.contains("vl Commits"), "{views_text}");

        let col_of = |needle: &str| {
            let byte_idx = views_text.find(needle).unwrap();
            unicode_width::UnicodeWidthStr::width(&views_text[..byte_idx]) as u16
        };
        assert_eq!(
            app.click_target_at(col_of("vc Checks"), views_row as u16),
            Some(ClickTarget::ReviewOpenCi)
        );
        assert_eq!(
            app.click_target_at(col_of("vt Comments"), views_row as u16),
            Some(ClickTarget::ReviewOpenComments)
        );
        assert_eq!(
            app.click_target_at(col_of("vl Commits"), views_row as u16),
            Some(ClickTarget::ReviewOpenCommits)
        );
    }

    #[test]
    fn overview_facet_rows_wrap_cleanly_on_narrow_panes() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 2;

        let prefix = Span::raw(" ");
        let (lines, clicks) = conversation_overview_facet_rows(
            &pr,
            &prefix,
            34,
            &OverviewFacetContext {
                is_local: false,
                total_comments: 2,
                comments_loading: false,
                spinner: "◦",
                commit_count: 4,
            },
        );
        assert!(lines.len() >= 2, "expected wrapping on 34 cols: {lines:?}");
        assert_eq!(clicks.len(), 3);
    }

    #[test]
    fn description_callout_renders_continuous_border_and_indented_wrapped_list_items() {
        use ratatui::{Terminal, backend::TestBackend, style::Color};

        let important_fg = Color::Rgb(130, 80, 223);
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = concat!(
            "> [!IMPORTANT]\n",
            "> マージの前に要確認\n",
            ">\n",
            "> - [#123 feat(router)](https://example.com/pull/123) 課題番号 (`ISSUE-12345`) を、`tracker` に登録する\n",
            "> - CI チェックの完了を確認した\n",
            ">\n",
            "> マージすると dev に反映されます\n",
        )
        .to_string();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pull_request);

        let width = 44u16;
        let height = 24u16;
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..height)
            .map(|y| {
                let mut text = String::new();
                let mut x = 0u16;
                while x < width {
                    let sym = buf.cell((x, y)).unwrap().symbol();
                    text.push_str(sym);
                    let w = unicode_width::UnicodeWidthStr::width(sym).max(1) as u16;
                    x = x.saturating_add(w);
                }
                text
            })
            .collect();

        let start_row = rows
            .iter()
            .position(|row| row.contains("Important"))
            .unwrap_or_else(|| panic!("Important header not rendered:\n{}", rows.join("\n")));
        let end_row = rows
            .iter()
            .position(|row| row.contains("マージすると"))
            .unwrap_or_else(|| panic!("callout footer not rendered:\n{}", rows.join("\n")));
        let border_col = (0..width)
            .find(|&x| buf.cell((x, start_row as u16)).unwrap().symbol() == "▎")
            .unwrap_or_else(|| panic!("missing callout border:\n{}", rows.join("\n")));

        // Every row inside the callout (including blank separators and wrapped list items)
        // must keep the continuous purple vertical border at the same column.
        for row in start_row..=end_row {
            let cell = buf.cell((border_col, row as u16)).unwrap();
            assert_eq!(
                cell.symbol(),
                "▎",
                "broken callout border at row {row}:\n{}",
                rows.join("\n")
            );
            assert_eq!(
                cell.fg,
                important_fg,
                "wrong callout border color at row {row}:\n{}",
                rows.join("\n")
            );
        }

        // Wrapped continuation of the bullet item must start indented after `▎     `.
        let wrapped_row = rows[start_row..=end_row]
            .iter()
            .position(|row| row.contains("tracker"))
            .map(|offset| start_row + offset)
            .unwrap_or_else(|| panic!("wrapped tracker row not rendered:\n{}", rows.join("\n")));
        for col in (border_col + 1)..=(border_col + 5) {
            assert_eq!(
                buf.cell((col, wrapped_row as u16)).unwrap().symbol(),
                " ",
                "wrapped callout list row {wrapped_row} missing hanging indent at col {col}:\n{}",
                rows.join("\n")
            );
        }
    }

    #[test]
    fn conversation_status_and_change_map_icons_adapt_to_nerd_mode() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 1);
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;

        for (merge_state, expected_unicode, expected_nerd) in [
            ("DIRTY", "✗ conflicts", "\u{ea76} conflicts"),
            ("BEHIND", "↓ behind", "\u{ea9a} behind"),
            ("UNSTABLE", "! unstable", "\u{ea6c} unstable"),
            (
                "HAS_HOOKS",
                "○ waiting on hooks",
                "\u{eb7c} waiting on hooks",
            ),
            ("BLOCKED", "✗ blocked", "\u{ea76} blocked"),
            ("UNKNOWN", "? merge status", "\u{eb32} merge status"),
        ] {
            pr.merge_state_status = Some(merge_state.to_string());
            let unicode = conversation_status_spans(&pr, None);
            assert!(
                unicode
                    .iter()
                    .any(|s| s.content.as_ref() == expected_unicode),
                "unicode for {merge_state}: {unicode:?}"
            );
            let nerd = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
                conversation_status_spans(&pr, None)
            });
            assert!(
                nerd.iter().any(|s| s.content.as_ref() == expected_nerd),
                "nerd for {merge_state}: {nerd:?}"
            );
        }

        let overview = crate::review_overview::ReviewOverview {
            substantive_files: 1,
            renames: vec![("old.rs".to_string(), "new.rs".to_string())],
            ..Default::default()
        };
        let nerd_loading = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            conversation_change_overview_loading_rows(&Span::raw("│ "), "⠋")
        });
        let loading_text: String = nerd_loading[0]
            .line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(
            loading_text.contains("\u{eab6} Change Map"),
            "{loading_text}"
        );

        let nerd_expanded = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            conversation_change_overview_rows(&overview, &Span::raw("│ "), 80, true)
        });
        let header_text: String = nerd_expanded[0]
            .line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(header_text.contains("\u{eab4} Change Map"), "{header_text}");
        let rename_text: String = nerd_expanded[1]
            .line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(
            rename_text.contains("\u{eae0} old.rs \u{ea9c} new.rs"),
            "{rename_text}"
        );

        let mut review_pr = crate::types::PullRequest::for_test("owner", "repo", 2);
        review_pr.base_ref_name = "main".to_string();
        review_pr.head_ref_name = "feat".to_string();
        review_pr.checks_state = crate::types::ChecksState::Pending;
        review_pr.review_decision = Some("REVIEW_REQUIRED".to_string());
        review_pr.required_approving_review_count = 1;
        review_pr.status_hydrated = true;
        review_pr.unresolved_threads_hydrated = true;
        review_pr.reviewers = vec![crate::types::ReviewerInfo {
            login: "backend".to_string(),
            state: crate::types::ReviewerState::Pending,
            is_bot: false,
            is_team: true,
        }];
        let owners = vec![
            rui_core::codeowners::OwnerGroup {
                owners: vec!["@org/backend".to_string()],
                approved: false,
            },
            rui_core::codeowners::OwnerGroup {
                owners: vec!["@org/infra".to_string()],
                approved: true,
            },
        ];
        let nerd_meta = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            meta_text(&conversation_overview_meta_lines(
                &review_pr,
                &Span::raw("│ "),
                true,
                Some(&owners),
                None,
            ))
        });
        assert!(
            nerd_meta[0].contains("\u{eabc} checks pending")
                && nerd_meta[0].contains("\u{ea70} review 0/1")
                && nerd_meta[0].contains("\u{ea9c} waiting on review"),
            "{:?}",
            nerd_meta[0]
        );
        assert!(
            nerd_meta[1].contains("main \u{ea9b} feat"),
            "{:?}",
            nerd_meta[1]
        );
        assert!(
            nerd_meta[2].contains("\u{eb7c} backend"),
            "{:?}",
            nerd_meta[2]
        );
        assert!(
            nerd_meta[3].contains("\u{eb77} infra") && nerd_meta[3].contains("\u{eb53} backend"),
            "{:?}",
            nerd_meta[3]
        );
    }

    fn build_large_image_table_app(row_count: usize) -> (App, String) {
        let mut body = String::from("| Row | Before | After |\n| --- | --- | --- |\n");
        let mut urls = Vec::new();
        for idx in 0..row_count {
            let before = format!("https://example.com/table-before-{idx}.png");
            let after = format!("https://example.com/table-after-{idx}.png");
            body.push_str(&format!(
                "| row-{idx} | <img width=\"400\" height=\"300\" alt=\"before-{idx}\" src=\"{before}\" /> | <img width=\"400\" height=\"300\" alt=\"after-{idx}\" src=\"{after}\" /> |\n"
            ));
            urls.push(before);
            urls.push(after);
        }

        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 1);
        pr.body = body.clone();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut picker = Picker::from_fontsize((8, 16));
        picker.set_protocol_type(ProtocolType::Halfblocks);
        app.set_image_picker(picker);
        for url in &urls {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(400, 300)),
            ));
        }
        app.set_review_pr_for_test(pr);
        app.set_diff_files_for_test(vec![crate::types::DiffFile::from_status(
            "README.md",
            "modified",
        )]);
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        (app, body)
    }

    fn buffer_rows(terminal: &ratatui::Terminal<ratatui::backend::TestBackend>) -> Vec<String> {
        let buf = terminal.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn large_image_table_in_description_scrolls_to_bottom_without_snapping_back() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let (mut app, _) = build_large_image_table_app(15);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        let initial_total = app.pr_panel_total_lines();
        assert!(
            initial_total > 120,
            "expected large rendered table height, got {initial_total}"
        );
        let expected_max_scroll = initial_total.saturating_sub(26);

        // Step-by-step scrolling down with Ctrl+d must keep advancing and never snap to top.
        let mut prev_scroll = app.diff_scroll();
        for _ in 0..25 {
            app.handle_key_for_test(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
            terminal.draw(|frame| app.draw(frame)).unwrap();
            app.reconcile_diff_scroll_after_draw();
            assert!(
                app.diff_scroll() >= prev_scroll,
                "scroll snapped backwards from {prev_scroll} to {}",
                app.diff_scroll()
            );
            assert_eq!(app.pr_panel_total_lines(), initial_total);
            prev_scroll = app.diff_scroll();
        }
        assert_eq!(app.diff_scroll(), expected_max_scroll);
        let rows = buffer_rows(&terminal);
        assert!(
            rows.iter().any(|row| row.contains("row-14")),
            "expected last table row to be visible at bottom:\n{}",
            rows.join("\n")
        );

        // Jumping directly to top then bottom with G must also stay at the bottom.
        app.handle_key_for_test(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        assert_eq!(app.diff_scroll(), 0);

        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        assert_eq!(
            app.diff_scroll(),
            expected_max_scroll,
            "G snapped back to scroll {}",
            app.diff_scroll()
        );
        assert_eq!(app.pr_panel_total_lines(), initial_total);
        let rows = buffer_rows(&terminal);
        assert!(
            rows.iter().any(|row| row.contains("row-14")),
            "expected last table row after G:\n{}",
            rows.join("\n")
        );
    }

    #[test]
    fn large_image_table_in_description_keeps_scroll_at_bottom_after_resize() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let (mut app, _) = build_large_image_table_app(15);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        let bottom_scroll = app.diff_scroll();
        assert!(bottom_scroll > 100, "got {bottom_scroll}");

        // Resize to a different width while scrolled to the bottom of the image table.
        let mut resized = Terminal::new(TestBackend::new(86, 30)).unwrap();
        resized.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();

        assert!(
            app.diff_scroll() > 100,
            "resize snapped scroll back to {}",
            app.diff_scroll()
        );
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        resized.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        assert!(
            app.diff_scroll() > 100,
            "G after resize snapped scroll back to {}",
            app.diff_scroll()
        );
        let rows = buffer_rows(&resized);
        assert!(
            rows.iter().any(|row| row.contains("row-14")),
            "expected last table row after resize:\n{}",
            rows.join("\n")
        );
    }

    #[test]
    fn markdown_may_exceed_line_estimate_detects_tables_media_and_snippets() {
        assert!(markdown_may_exceed_line_estimate(
            "![img](https://example.com/a.png)"
        ));
        assert!(markdown_may_exceed_line_estimate(
            "| a | b |\n| --- | --- |"
        ));
        assert!(markdown_may_exceed_line_estimate("<IMG src=\"a.png\" />"));
        assert!(markdown_may_exceed_line_estimate(
            "<TABLE><tr><td>x</td></tr></TABLE>"
        ));
        assert!(markdown_may_exceed_line_estimate(
            "<video src=\"demo.mp4\"></video>"
        ));
        assert!(markdown_may_exceed_line_estimate(
            "https://github.com/owner/repo/blob/abc/src/lib.rs#L1-L20"
        ));
        assert!(!markdown_may_exceed_line_estimate(
            "Plain paragraph with **bold** text and [a link](https://example.com)."
        ));
    }

    #[test]
    fn large_image_table_preserves_scroll_on_initial_draw_when_already_scrolled() {
        use ratatui::{Terminal, backend::TestBackend};

        let (mut app, _) = build_large_image_table_app(15);
        app.set_diff_scroll_for_test(110);
        app.set_diff_cursor_for_test(120);

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();

        assert_eq!(
            app.diff_scroll(),
            110,
            "initial draw at restored scroll snapped back to {}",
            app.diff_scroll()
        );
        assert!(app.pr_panel_total_lines() > 130);
    }

    #[test]
    fn activity_comment_with_large_image_table_keeps_measured_height_when_scrolled_past() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let (mut app, table_body) = build_large_image_table_app(15);
        let trailing_body = (0..60)
            .map(|i| format!("trailing-line-{i}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        app.set_pr_panel_view_for_test(crate::types::PrPanelView::Activity);
        app.set_timeline_for_test(vec![
            crate::types::TimelineEntry::IssueComment {
                id: Some(1),
                author: "alice".into(),
                body: table_body,
                created_at: "2026-01-01T00:00:00Z".into(),
                reactions: HashMap::new(),
                is_minimized: false,
            },
            crate::types::TimelineEntry::IssueComment {
                id: Some(2),
                author: "bob".into(),
                body: trailing_body,
                created_at: "2026-01-01T00:01:00Z".into(),
                reactions: HashMap::new(),
                is_minimized: false,
            },
        ]);

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();

        // Scroll past the table comment into the trailing comment.
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        let total_at_bottom = app.pr_panel_total_lines();

        // Draw again at the bottom when the first comment is now far above the viewport:
        // its measured height must remain intact so the trailing comment does not jump up.
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        assert_eq!(app.pr_panel_total_lines(), total_at_bottom);
        assert!(app.diff_scroll() > 150, "got {}", app.diff_scroll());
        let rows = buffer_rows(&terminal);
        assert!(
            rows.iter().any(|row| row.contains("trailing-line-59")),
            "expected final trailing comment line:\n{}",
            rows.join("\n")
        );
    }
}
