use crate::types::{PrStatePresentation as _, PullRequestPresentation as _};
use std::collections::{HashMap, HashSet};

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph},
};

use crate::app::App;
use crate::types::PullRequest;
#[cfg(test)]
use crate::ui::popup::selection_scroll_offset;
use crate::ui::popup::{
    FilterPopupOption, PopupAccent, draw_filter_popup, draw_filter_popup_with_help, normal_style,
    popup_help, render_popup_shell, selection_marker,
};
#[cfg(test)]
use crate::ui::title_field;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy)]
struct ListRowContext<'a> {
    always_show_labels: &'a [String],
    selected: bool,
    marked: bool,
    is_muted: bool,
    show_repo: bool,
    /// Local worktree review: there is no GitHub PR behind the row, so review
    /// state is not just empty, it does not exist.
    local_mode: bool,
    author_color: Color,
    user_colors: Option<&'a HashMap<String, Color>>,
    columns: PrListColumns,
}

/// Display widths shared by every visible row so each element starts at the
/// same column. A width of 0 means "render at natural width" outside compact
/// rows, where zero-width columns are omitted.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct PrListColumns {
    repo: usize,
    number: usize,
    commit_type: usize,
    scope: usize,
    title: usize,
    branch: usize,
    author: usize,
    /// Tail columns. A width of 0 means no visible row has that element, so the
    /// column is dropped entirely instead of eating space.
    assignees: usize,
    review: usize,
    additions: usize,
    deletions: usize,
    comments: usize,
    /// Labels are the last column, so nothing has to line up after them: this
    /// width only reserves room against the title budget.
    labels: usize,
    /// Narrow rows keep the original PR title intact instead of splitting its
    /// conventional prefix into separate columns.
    compact: bool,
    /// How many columns of `TAIL_DROP_ORDER` are left out to keep the title
    /// readable.
    dropped: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TailColumn {
    Labels,
    Branch,
    Assignees,
    Comments,
    Deletions,
    Additions,
}

/// Least useful first; the title outranks every column here.
const TAIL_DROP_ORDER: [TailColumn; 6] = [
    TailColumn::Labels,
    TailColumn::Branch,
    TailColumn::Assignees,
    TailColumn::Comments,
    TailColumn::Deletions,
    TailColumn::Additions,
];

impl PrListColumns {
    fn shows(&self, column: TailColumn) -> bool {
        !TAIL_DROP_ORDER[..self.dropped].contains(&column)
    }

    fn shown_width(&self, column: TailColumn, width: usize) -> usize {
        if self.shows(column) { width } else { 0 }
    }
}

const MIN_TITLE_WIDTH: usize = 20;
const BRANCH_COLUMN_MAX: usize = 32;
/// How much of the row labels may claim before the rest becomes a `+N` count.
const LABELS_COLUMN_MAX: usize = 24;
const DATE_WIDTH: usize = 8;
/// Cap the commit-type column so an unusually long prefix before `: ` cannot
/// crowd out the title. Standard conventional types (`refactor!`) are <= 9 cols.
pub(crate) const COMMIT_TYPE_COLUMN_MAX: usize = 12;
/// Scope tint: readable but quieter than the title, and clear of the cyan the
/// repo column uses.
pub(crate) fn scope_color() -> Color {
    crate::ui::theme::scope()
}

/// `feat(catalog-api)!: subject` split into the parts the row renders as
/// separate columns. The prefix repeats on nearly every title, so keeping it
/// out of the title column buys back a lot of room.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ConventionalTitle<'a> {
    kind: &'a str,
    breaking: bool,
    pub(crate) scope: Option<&'a str>,
    subject: &'a str,
}

pub(crate) fn parse_conventional_title(title: &str) -> Option<ConventionalTitle<'_>> {
    let (head, subject) = title.split_once(": ")?;
    let (head, breaking) = match head.strip_suffix('!') {
        Some(head) => (head, true),
        None => (head, false),
    };
    let (kind, scope) = match head.split_once('(') {
        Some((kind, rest)) => (kind, Some(rest.strip_suffix(')')?)),
        None => (head, None),
    };
    if kind.is_empty() || !kind.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    if scope.is_some_and(|scope| scope.is_empty() || scope.contains(['(', ')'])) {
        return None;
    }
    if subject.is_empty() {
        return None;
    }
    Some(ConventionalTitle {
        kind,
        breaking,
        scope,
        subject,
    })
}

/// Every conventional type the list knows how to colour, in legend order.
pub const COMMIT_TYPES: [&str; 11] = [
    "feat", "fix", "refactor", "perf", "test", "docs", "ci", "build", "style", "chore", "revert",
];

/// Colour per conventional commit type.
pub fn commit_type_color(kind: &str) -> Color {
    if kind.eq_ignore_ascii_case("feat") {
        crate::ui::theme::green()
    } else if kind.eq_ignore_ascii_case("fix")
        || kind.eq_ignore_ascii_case("hotfix")
        || kind.eq_ignore_ascii_case("revert")
    {
        crate::ui::theme::red()
    } else if kind.eq_ignore_ascii_case("refactor") {
        crate::ui::theme::blue()
    } else if kind.eq_ignore_ascii_case("perf") {
        crate::ui::theme::cyan()
    } else if kind.eq_ignore_ascii_case("test") {
        crate::ui::theme::yellow()
    } else if kind.eq_ignore_ascii_case("docs") {
        crate::ui::theme::gray()
    } else if kind.eq_ignore_ascii_case("ci") || kind.eq_ignore_ascii_case("build") {
        crate::ui::theme::magenta()
    } else {
        crate::ui::theme::dark_gray()
    }
}

pub(crate) fn commit_type_text(parsed: &ConventionalTitle<'_>) -> String {
    if parsed.breaking {
        format!("{}!", parsed.kind)
    } else {
        parsed.kind.to_string()
    }
}

pub(crate) fn commit_type_style(parsed: &ConventionalTitle<'_>) -> Style {
    if parsed.breaking {
        return Style::default()
            .fg(crate::ui::theme::red())
            .add_modifier(Modifier::BOLD);
    }
    Style::default().fg(commit_type_color(parsed.kind))
}

/// The part of the title left once the conventional prefix moves to its own
/// columns. Non-conventional titles keep their whole text.
pub(crate) fn title_subject(title: &str) -> &str {
    parse_conventional_title(title).map_or(title, |parsed| parsed.subject)
}

fn spans_width(spans: &[Span<'_>]) -> usize {
    use unicode_width::UnicodeWidthStr;

    spans.iter().map(|span| span.content.width()).sum()
}

/// Compact rows spend one column on mark/selection/connector, one on the
/// action mark, plus one gap.
const COMPACT_MARKER_WIDTH: usize = 3;

fn compact_prefix_width(repo: usize) -> usize {
    COMPACT_MARKER_WIDTH + if repo > 0 { repo + 1 } else { 0 }
}

/// The one thing the row asks of the viewer, if any: a reply or a fix on their
/// own PR, a merge, a review they can unblock, or a review someone requested
/// from them.
fn compact_action_mark(pr: &crate::types::PullRequest, is_muted: bool) -> Span<'static> {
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
fn compact_title_spans(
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

#[cfg(test)]
fn pr_list_columns(
    visible: &[usize],
    pull_requests: &[crate::types::PullRequest],
    row_width: u16,
    show_repo: bool,
    local_mode: bool,
) -> PrListColumns {
    pr_list_columns_with_priority(
        visible,
        pull_requests,
        row_width,
        show_repo,
        local_mode,
        &[],
    )
}

fn decimal_digits(mut n: u64) -> usize {
    let mut digits = 1;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

fn assignee_group_width(pr: &crate::types::PullRequest) -> usize {
    if pr.assignees.is_empty() || pr.assignees.iter().all(|a| a == &pr.author) {
        return 0;
    }
    spans_width(&assignee_group(pr, None))
}

fn review_group_width(pr: &crate::types::PullRequest, local_mode: bool) -> usize {
    if local_mode {
        return 0;
    }
    if pr.review_decision.is_none()
        && pr.reviewers.is_empty()
        && pr.required_approving_review_count == 0
        && !pr.requires_code_owner_reviews
    {
        return 2 + "—".width();
    }
    spans_width(&review_group(pr, local_mode))
}

fn comments_group_width(pr: &crate::types::PullRequest) -> usize {
    if pr.state == crate::types::PrState::Open
        && pr.is_author
        && pr.unresolved_review_thread_count > 0
    {
        spans_width(&comments_group(pr))
    } else {
        0
    }
}

fn pr_list_columns_with_priority(
    visible: &[usize],
    pull_requests: &[crate::types::PullRequest],
    row_width: u16,
    show_repo: bool,
    local_mode: bool,
    always_show_labels: &[String],
) -> PrListColumns {
    use unicode_width::UnicodeWidthStr;

    let mut repo = 0usize;
    let mut number_digits = 0usize;
    let mut author = 0usize;
    let mut commit_type = 0usize;
    let mut scope = 0usize;
    let mut title_subject_max = 0usize;
    let mut compact_title_max = 0usize;
    let mut branch = 0usize;
    let mut assignees = 0usize;
    let mut review = 0usize;
    let mut comments = 0usize;
    let mut additions = 0usize;
    let mut deletions = 0usize;
    let mut labels = 0usize;

    for pr in visible.iter().filter_map(|&index| pull_requests.get(index)) {
        if show_repo {
            repo = repo.max(pr.owner.width() + 1 + pr.repo.width());
        }
        number_digits = number_digits.max(decimal_digits(pr.number));
        author = author.max(pr.author.width());
        if let Some(parsed) = parse_conventional_title(&pr.title) {
            commit_type = commit_type.max(commit_type_text(&parsed).width());
            let scope_width = parsed.scope.map_or(0, |s| s.width());
            if scope_width > 0 {
                scope = scope.max(scope_width);
            }
            let subject_width = parsed.subject.width();
            title_subject_max = title_subject_max.max(subject_width);
            compact_title_max = compact_title_max
                .max(if scope_width > 0 { scope_width + 1 } else { 0 } + subject_width);
        } else {
            let title_width = pr.title.width();
            title_subject_max = title_subject_max.max(title_width);
            compact_title_max = compact_title_max.max(title_width);
        }
        branch = branch.max(pr.head_ref_name.width());
        assignees = assignees.max(assignee_group_width(pr));
        review = review.max(review_group_width(pr, local_mode));
        comments = comments.max(comments_group_width(pr));
        if has_diffstat(pr) {
            additions = additions.max(3 + decimal_digits(pr.additions));
            deletions = deletions.max(2 + decimal_digits(pr.deletions));
        }
        if !pr.labels.is_empty() {
            labels = labels.max(spans_width(&build_pr_label_spans_with_priority(
                pr,
                always_show_labels,
            )));
        }
    }

    let number = number_digits.max(5);
    let commit_type = commit_type.min(COMMIT_TYPE_COLUMN_MAX);
    let branch = branch.min(BRANCH_COLUMN_MAX);

    // Fixed prefix: mark, selection, stack connector, checks/conflict, gap, state.
    let prefix = 11
        + if show_repo { repo + 2 } else { 0 }
        + number
        + 4
        + if commit_type > 0 { commit_type + 1 } else { 0 }
        + if scope > 0 { scope + 1 } else { 0 };
    let mut wide = PrListColumns {
        repo,
        number,
        commit_type,
        scope,
        title: 0,
        branch,
        author,
        assignees,
        review,
        additions,
        deletions,
        comments,
        labels,
        compact: false,
        dropped: 0,
    };
    let title_room = |columns: &PrListColumns| {
        let branch = columns.shown_width(TailColumn::Branch, columns.branch);
        let tail = 2
            + if branch > 0 { branch + 2 } else { 0 }
            + DATE_WIDTH
            + 3
            + columns.author
            + columns.shown_width(TailColumn::Assignees, columns.assignees)
            + columns.review
            + columns.shown_width(TailColumn::Additions, columns.additions)
            + columns.shown_width(TailColumn::Deletions, columns.deletions)
            + columns.shown_width(TailColumn::Comments, columns.comments)
            + columns.shown_width(TailColumn::Labels, columns.labels);
        (row_width as usize).saturating_sub(prefix + tail)
    };
    while title_room(&wide) < MIN_TITLE_WIDTH && wide.dropped < TAIL_DROP_ORDER.len() {
        wide.dropped += 1;
    }
    let available_title_width = title_room(&wide);
    let compact = available_title_width < MIN_TITLE_WIDTH;
    if compact {
        let compact_repo_width = if show_repo {
            repo.min(
                (row_width as usize).saturating_sub(compact_prefix_width(0) + MIN_TITLE_WIDTH + 1),
            )
        } else {
            0
        };
        let title_budget =
            (row_width as usize).saturating_sub(compact_prefix_width(compact_repo_width));
        return PrListColumns {
            repo: compact_repo_width,
            number: 0,
            commit_type: 0,
            scope: 0,
            title: compact_title_max.min(title_budget),
            branch,
            author,
            assignees,
            review,
            additions,
            deletions,
            comments,
            labels,
            compact: true,
            dropped: 0,
        };
    }
    PrListColumns {
        title: title_subject_max.min(available_title_width),
        ..wide
    }
}

type PrRowBadges = Vec<Vec<(String, Color)>>;

struct PrListColumnsCache {
    visible: std::rc::Rc<Vec<usize>>,
    pr_version: usize,
    pr_status_generation: usize,
    items_width: u16,
    show_repo: bool,
    local_mode: bool,
    agent_column_width: usize,
    always_show_labels: Vec<String>,
    row_badges: std::rc::Rc<PrRowBadges>,
    row_badge_width: usize,
    columns: PrListColumns,
}

struct PrListDerived {
    common_repo: Option<String>,
    stack_connectors: std::rc::Rc<HashMap<usize, &'static str>>,
    visible_pos_by_pr: std::rc::Rc<HashMap<usize, usize>>,
}

struct PrListDerivedCache {
    visible: std::rc::Rc<Vec<usize>>,
    pr_version: usize,
    show_pr_history: bool,
    common_repo: Option<String>,
    stack_connectors: std::rc::Rc<HashMap<usize, &'static str>>,
    visible_pos_by_pr: std::rc::Rc<HashMap<usize, usize>>,
}

thread_local! {
    static PR_LIST_DERIVED_CACHE: std::cell::RefCell<Option<PrListDerivedCache>> =
        const { std::cell::RefCell::new(None) };
    static PR_LIST_COLUMNS_CACHE: std::cell::RefCell<Option<PrListColumnsCache>> =
        const { std::cell::RefCell::new(None) };
}

fn cached_pr_list_derived(visible: &std::rc::Rc<Vec<usize>>, app: &App) -> PrListDerived {
    let pr_version = app.pr_version();
    let show_pr_history = app.show_pr_history();
    PR_LIST_DERIVED_CACHE.with(|cell| {
        if let Some(cached) = cell.borrow().as_ref()
            && std::rc::Rc::ptr_eq(&cached.visible, visible)
            && cached.pr_version == pr_version
            && cached.show_pr_history == show_pr_history
        {
            return PrListDerived {
                common_repo: cached.common_repo.clone(),
                stack_connectors: std::rc::Rc::clone(&cached.stack_connectors),
                visible_pos_by_pr: std::rc::Rc::clone(&cached.visible_pos_by_pr),
            };
        }

        let common_repo = common_visible_repo(visible, app.pull_requests());
        let stack_connectors = std::rc::Rc::new(if show_pr_history {
            HashMap::new()
        } else {
            stack_connectors(visible, app.pull_requests())
        });
        let visible_pos_by_pr = std::rc::Rc::new(
            visible
                .iter()
                .enumerate()
                .map(|(pos, &pr_index)| (pr_index, pos))
                .collect::<HashMap<_, _>>(),
        );
        *cell.borrow_mut() = Some(PrListDerivedCache {
            visible: std::rc::Rc::clone(visible),
            pr_version,
            show_pr_history,
            common_repo: common_repo.clone(),
            stack_connectors: std::rc::Rc::clone(&stack_connectors),
            visible_pos_by_pr: std::rc::Rc::clone(&visible_pos_by_pr),
        });
        PrListDerived {
            common_repo,
            stack_connectors,
            visible_pos_by_pr,
        }
    })
}

fn pr_list_row_height(position: usize, row: &crate::app::pr_sections::PrListRow) -> usize {
    match row {
        crate::app::pr_sections::PrListRow::Pr(_) => 1,
        crate::app::pr_sections::PrListRow::Group { .. } if position == 0 => 1,
        crate::app::pr_sections::PrListRow::Group { .. } => 2,
    }
}

fn pr_list_visible_bounds(
    rows: &[crate::app::pr_sections::PrListRow],
    selected: Option<usize>,
    offset: usize,
    max_height: usize,
) -> (usize, usize) {
    if rows.is_empty() || max_height == 0 {
        return (0, 0);
    }
    let last_valid = rows.len() - 1;
    let selected = selected.map(|index| index.min(last_valid));
    let offset = offset.min(last_valid);

    let mut first = offset;
    let mut last = offset;
    let mut height = 0;
    for (pos, row) in rows.iter().enumerate().skip(offset) {
        let row_height = pr_list_row_height(pos, row);
        if height + row_height > max_height {
            break;
        }
        height += row_height;
        last += 1;
    }

    let target = selected.unwrap_or(offset);
    while target >= last {
        height = height.saturating_add(pr_list_row_height(last, &rows[last]));
        last += 1;
        while height > max_height && first < last {
            height = height.saturating_sub(pr_list_row_height(first, &rows[first]));
            first += 1;
        }
    }
    while target < first {
        first -= 1;
        height = height.saturating_add(pr_list_row_height(first, &rows[first]));
        while height > max_height && first < last {
            last -= 1;
            height = height.saturating_sub(pr_list_row_height(last, &rows[last]));
        }
    }

    (first, last)
}

#[allow(clippy::too_many_arguments)]
fn pr_list_max_row_width_with_flat(
    columns: PrListColumns,
    row_badge_width: usize,
    agent_column_width: usize,
    show_repo: bool,
    list_rows: &[crate::app::pr_sections::PrListRow],
    items_width: usize,
    flat_rows: bool,
) -> usize {
    let mut max_width = 0usize;
    let mut has_pr = false;
    if flat_rows {
        has_pr = !list_rows.is_empty();
    } else {
        for row in list_rows {
            match row {
                crate::app::pr_sections::PrListRow::Pr(_) => has_pr = true,
                crate::app::pr_sections::PrListRow::Group { name, count, .. } => {
                    let header_min = 4 + name.width() + 3 + decimal_digits(*count as u64);
                    max_width = max_width.max(items_width.max(header_min));
                }
            }
        }
    }
    if has_pr {
        let head = if columns.compact {
            COMPACT_MARKER_WIDTH
                + if show_repo && columns.repo > 0 {
                    columns.repo + 1
                } else {
                    0
                }
                + agent_column_width
                + columns.title
        } else {
            11 + if show_repo { columns.repo + 2 } else { 0 }
                + 2
                + agent_column_width
                + columns.number.max(5)
                + 2
                + if columns.commit_type > 0 {
                    columns.commit_type + 1
                } else {
                    0
                }
                + if columns.scope > 0 {
                    columns.scope + 1
                } else {
                    0
                }
                + columns.title
        };
        let tail = row_badge_width
            + if columns.branch > 0 && columns.shows(TailColumn::Branch) {
                columns.branch + 2
            } else {
                0
            }
            + 2
            + DATE_WIDTH
            + 3
            + columns.author
            + columns.shown_width(TailColumn::Assignees, columns.assignees)
            + columns.review
            + columns.shown_width(TailColumn::Additions, columns.additions)
            + columns.shown_width(TailColumn::Deletions, columns.deletions)
            + columns.shown_width(TailColumn::Comments, columns.comments)
            + columns.shown_width(TailColumn::Labels, columns.labels);
        max_width = max_width.max(head + tail);
    }
    max_width
}

#[cfg(test)]
fn pr_list_max_row_width(
    columns: PrListColumns,
    row_badge_width: usize,
    agent_column_width: usize,
    show_repo: bool,
    list_rows: &[crate::app::pr_sections::PrListRow],
    items_width: usize,
) -> usize {
    pr_list_max_row_width_with_flat(
        columns,
        row_badge_width,
        agent_column_width,
        show_repo,
        list_rows,
        items_width,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn cached_pr_list_columns(
    visible: &std::rc::Rc<Vec<usize>>,
    app: &App,
    items_width: u16,
    show_repo: bool,
    agent_column_width: usize,
) -> (std::rc::Rc<PrRowBadges>, usize, PrListColumns) {
    use unicode_width::UnicodeWidthStr;

    let pr_version = app.pr_version();
    let pr_status_generation = app.pr_status_generation();
    let local_mode = app.local_mode();
    let always_show_labels = app.always_show_labels();

    PR_LIST_COLUMNS_CACHE.with(|cell| {
        if let Some(cached) = cell.borrow().as_ref()
            && std::rc::Rc::ptr_eq(&cached.visible, visible)
            && cached.pr_version == pr_version
            && cached.pr_status_generation == pr_status_generation
            && cached.items_width == items_width
            && cached.show_repo == show_repo
            && cached.local_mode == local_mode
            && cached.agent_column_width == agent_column_width
            && cached.always_show_labels.as_slice() == always_show_labels
        {
            return (
                std::rc::Rc::clone(&cached.row_badges),
                cached.row_badge_width,
                cached.columns,
            );
        }

        let row_badges = std::rc::Rc::new(
            visible
                .iter()
                .map(|&index| row_pr_badges(&app.pull_requests()[index]))
                .collect::<Vec<_>>(),
        );
        let row_badge_width = row_badges
            .iter()
            .map(|badges| {
                badges
                    .iter()
                    .map(|(badge, _)| badge.width() + 2)
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0);
        let columns = pr_list_columns_with_priority(
            visible,
            app.pull_requests(),
            items_width.saturating_sub((row_badge_width + agent_column_width) as u16),
            show_repo,
            local_mode,
            always_show_labels,
        );
        *cell.borrow_mut() = Some(PrListColumnsCache {
            visible: std::rc::Rc::clone(visible),
            pr_version,
            pr_status_generation,
            items_width,
            show_repo,
            local_mode,
            agent_column_width,
            always_show_labels: always_show_labels.to_vec(),
            row_badges: std::rc::Rc::clone(&row_badges),
            row_badge_width,
            columns,
        });
        (row_badges, row_badge_width, columns)
    })
}

fn pr_list_border_style() -> Style {
    super::focused_panel_border_style()
}

fn selected_pr_row_style() -> Style {
    Style::default().bg(super::theme::selected_row_bg())
}

fn pr_row_style(selected: bool, marked: bool) -> Option<Style> {
    match (selected, marked) {
        (true, true) => Some(Style::default().bg(super::theme::marked_selected_row_bg())),
        (true, false) => Some(selected_pr_row_style()),
        (false, true) => Some(Style::default().bg(super::theme::marked_row_bg())),
        (false, false) => None,
    }
}

const SPLASH_LOCKUP_MIN_ROWS: u16 = 10;
const SPLASH_LOCKUP_MIN_COLS: u16 = 34;
const SPLASH_MASCOT_MIN_ROWS: u16 = 8;
const SPLASH_MASCOT_MIN_COLS: u16 = 16;
const SPLASH_LOCKUP_GAP: &str = "   ";
const SPLASH_LOCKUP_WIDTH: usize = 11 + SPLASH_LOCKUP_GAP.len() + 17;

fn startup_splash_lines(
    tick: usize,
    repository: &str,
    spinner: &str,
    rows: u16,
    cols: u16,
) -> Vec<Line<'static>> {
    let show_lockup = rows >= SPLASH_LOCKUP_MIN_ROWS && cols >= SPLASH_LOCKUP_MIN_COLS;
    let show_mascot =
        !show_lockup && rows >= SPLASH_MASCOT_MIN_ROWS && cols >= SPLASH_MASCOT_MIN_COLS;
    let mut lines = Vec::new();

    if show_lockup {
        lines.extend(splash_lockup_lines(tick));
        lines.push(splash_wordmark_underline(tick));
        lines.push(Line::raw(""));
    } else if show_mascot {
        lines.extend(super::mascot_lines_mood(tick, super::MascotMood::Happy));
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "rui",
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        )));
    } else if rows >= 3 {
        lines.push(Line::from(Span::styled(
            "rui",
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        )));
        if rows >= 4 {
            lines.push(Line::raw(""));
        }
    }
    if rows >= 2 {
        lines.push(Line::from(Span::styled(
            repository.to_string(),
            Style::default().fg(crate::ui::theme::text_body()),
        )));
    }
    lines.push(Line::from(vec![
        Span::styled(
            spinner.to_string(),
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            " fetching pull requests",
            Style::default().fg(crate::ui::theme::text_muted()),
        ),
    ]));
    lines
}

pub(crate) fn draw_startup_splash_content(
    frame: &mut Frame,
    area: Rect,
    tick: usize,
    repository: &str,
    spinner: &str,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let lines = startup_splash_lines(tick, repository, spinner, area.height, area.width);
    let text_height = lines.len() as u16;
    let pad = area.height.saturating_sub(text_height) / 2;
    let content = Rect::new(
        area.x,
        area.y + pad,
        area.width,
        area.height.saturating_sub(pad),
    );
    frame.render_widget(
        Paragraph::new(Text::from(lines)).alignment(Alignment::Center),
        content,
    );
}

fn draw_startup_splash(frame: &mut Frame, app: &App, area: Rect) {
    draw_startup_splash_content(
        frame,
        area,
        app.tick_count(),
        &app.repository_label(),
        app.spinner_frame(),
    );
}

fn splash_wordmark_lines() -> Vec<Line<'static>> {
    // Lowercase "rui" in half-block pixels (17x8 -> 17x4 cells) matching the top bar brand.
    // 0 = transparent, 1 = cyan ink, 2 = yellow accent dot on 'i'.
    const ART: &[&[u8]] = &[
        &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2],
        &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        &[1, 1, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        &[1, 1, 1, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        &[1, 1, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        &[1, 1, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        &[1, 1, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0, 1, 1],
    ];
    let palette = [
        None,
        Some(crate::ui::theme::cyan()),
        Some(crate::ui::theme::yellow()),
    ];
    super::render_half_block_rows(ART, &palette)
}

fn splash_lockup_lines(tick: usize) -> Vec<Line<'static>> {
    let mascot = super::mascot_lines_mood(tick, super::MascotMood::Happy);
    let wordmark = splash_wordmark_lines();
    mascot
        .into_iter()
        .zip(wordmark)
        .map(|(left, right)| {
            let mut spans = left.spans;
            spans.push(Span::raw(SPLASH_LOCKUP_GAP));
            spans.extend(right.spans);
            Line::from(spans)
        })
        .collect()
}

fn splash_wordmark_underline(tick: usize) -> Line<'static> {
    let span = SPLASH_LOCKUP_WIDTH - 1;
    let cycle = span * 2;
    let step = (tick / 2) % cycle;
    let head = if step <= span { step } else { cycle - step };
    let cyan = Style::default().fg(crate::ui::theme::cyan());
    let base = Style::default().fg(crate::ui::theme::border());
    let spans = (0..SPLASH_LOCKUP_WIDTH)
        .map(|col| match col.abs_diff(head) {
            0..=1 => Span::styled("━", cyan),
            2 => Span::styled("─", cyan),
            _ => Span::styled("─", base),
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}

fn list_header_right_spans(app: &App) -> Vec<Span<'static>> {
    let mut right = Vec::new();
    if let Some(age) = app.pr_list_stale_label() {
        right.push(Span::styled("stale ", super::theme::muted()));
        right.push(Span::styled(
            format!("{age} "),
            Style::default().fg(super::theme::yellow()),
        ));
    }
    right
}

fn list_panel_sort_spans(app: &App) -> Vec<Span<'static>> {
    vec![
        Span::styled(" sort ", super::theme::muted()),
        Span::styled(
            format!("{}{} ", app.sort_key().label(), app.sort_dir().icon()),
            Style::default().fg(super::theme::text_body()),
        ),
    ]
}

fn fit_list_panel_title_spans(
    mut spans: Vec<Span<'static>>,
    max_width: usize,
) -> Vec<Span<'static>> {
    while spans_width(&spans) > max_width {
        let Some(field_start) = spans
            .iter()
            .rposition(|span| span.content == super::theme::VERTICAL_SEPARATOR)
        else {
            break;
        };
        spans.truncate(field_start);
    }
    spans
}

fn list_panel_title_spans(app: &App, max_width: usize) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(
        " Pull Requests",
        Style::default()
            .fg(super::theme::white())
            .add_modifier(Modifier::BOLD),
    )];
    let chips = list_filter_chip_spans(app);
    spans.extend(chips);
    spans = fit_list_panel_title_spans(spans, max_width.saturating_sub(1));
    spans.push(Span::raw(" "));
    spans
}

fn list_filter_chip_spans(app: &App) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let owner_filter = app.pr_owner_filter();
    if app.show_pr_history() {
        spans.extend(crate::ui::title_filter_chip(
            "history: all states",
            crate::ui::theme::magenta(),
        ));
    }
    if !owner_filter.is_all() {
        use crate::types::PrOwnerKind;
        let values = [
            (
                PrOwnerKind::Requested,
                "requested",
                crate::ui::theme::yellow(),
            ),
            (PrOwnerKind::Mine, "mine", crate::ui::theme::magenta()),
            (PrOwnerKind::Involved, "involved", crate::ui::theme::link()),
            (PrOwnerKind::Other, "other", crate::ui::theme::dark_gray()),
        ]
        .into_iter()
        .filter_map(|(kind, label, color)| {
            owner_filter
                .0
                .contains(&kind)
                .then_some((label.to_string(), color))
        })
        .collect::<Vec<_>>();
        let mut parts = vec![("owner ".to_string(), crate::ui::theme::text_muted())];
        for (index, (label, color)) in values.into_iter().enumerate() {
            if index > 0 {
                parts.push((", ".to_string(), crate::ui::theme::text_muted()));
            }
            parts.push((label, color));
        }
        spans.extend(crate::ui::title_filter_chip_parts(parts));
    }
    match app.draft_filter() {
        crate::types::DraftFilter::All => {}
        crate::types::DraftFilter::Open => {
            spans.extend(crate::ui::title_filter_chip(
                "Open only",
                crate::ui::theme::green(),
            ));
        }
        crate::types::DraftFilter::Draft => {
            spans.extend(crate::ui::title_filter_chip(
                "Draft only",
                crate::ui::theme::dark_gray(),
            ));
        }
    }
    if app.attention_filter() != crate::types::AttentionFilter::All {
        spans.extend(crate::ui::title_filter_chip(
            &format!("Attention {}", app.attention_filter().label()),
            crate::ui::theme::yellow(),
        ));
    }
    if !app.hide_muted() {
        spans.extend(crate::ui::title_filter_chip(
            "Muted",
            crate::ui::theme::dark_gray(),
        ));
    }
    if !app.ci_filter().is_all() {
        let filter = app.ci_filter();
        let mut values = Vec::new();
        if filter.contains(crate::types::CiState::Passed) {
            values.push((
                super::icons::ci_filter_chip_icon(crate::types::CiState::Passed).to_string(),
                crate::ui::theme::green(),
            ));
        }
        if filter.contains(crate::types::CiState::Failed) {
            values.push((
                super::icons::ci_filter_chip_icon(crate::types::CiState::Failed).to_string(),
                crate::ui::theme::red(),
            ));
        }
        if filter.contains(crate::types::CiState::Pending) {
            values.push((
                super::icons::ci_filter_chip_icon(crate::types::CiState::Pending).to_string(),
                crate::ui::theme::yellow(),
            ));
        }
        let mut parts = vec![("CI ".to_string(), crate::ui::theme::text_muted())];
        for (index, (value, color)) in values.into_iter().enumerate() {
            if index > 0 {
                parts.push((", ".to_string(), crate::ui::theme::text_muted()));
            }
            parts.push((value, color));
        }
        spans.extend(crate::ui::title_filter_chip_parts(parts));
    }
    spans
}

fn empty_pr_list_lines(
    tick: usize,
    owner_filter_is_all: bool,
    show_pr_history: bool,
) -> Vec<Line<'static>> {
    let mut lines = super::mascot_lines_mood(tick, super::MascotMood::Happy);
    lines.push(Line::raw(""));
    let (heading, subtitle, hints): (&str, Option<&str>, Vec<(&str, &str)>) = if show_pr_history {
        (
            "No PR history found.",
            None,
            vec![("fh", "open PRs"), ("O", "open by URL")],
        )
    } else if owner_filter_is_all {
        (
            "No open pull requests.",
            None,
            vec![
                ("fh", "my history"),
                ("O", "open by URL"),
                ("Ctrl-r", "refresh"),
            ],
        )
    } else {
        (
            "All clear! No review requests.",
            Some("Showing PRs you're involved in"),
            vec![
                ("fo", "all open PRs"),
                ("fh", "history"),
                ("O", "open by URL"),
            ],
        )
    };
    lines.push(Line::from(Span::styled(
        heading,
        Style::default().fg(crate::ui::theme::green()),
    )));
    if let Some(subtitle) = subtitle {
        lines.push(Line::from(Span::styled(subtitle, super::theme::muted())));
    }
    lines.push(Line::raw(""));
    let mut hint_spans = Vec::new();
    for (idx, (key, label)) in hints.into_iter().enumerate() {
        if idx > 0 {
            hint_spans.push(Span::raw("   "));
        }
        hint_spans.push(Span::styled(
            format!("{key} "),
            Style::default()
                .fg(super::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ));
        hint_spans.push(Span::styled(label, super::theme::muted()));
    }
    lines.push(Line::from(hint_spans));
    lines
}

fn draw_filtered_empty_pr_list(frame: &mut Frame, app: &App, area: Rect) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let total = app.pull_requests().len();
    let heading = if !app.search_query().is_empty() {
        format!("No pull requests matching \"{}\"", app.search_query())
    } else {
        "No pull requests match the active filters".to_string()
    };
    let subtitle = format!("{total} pull request(s) hidden by current filters");

    let mut hints: Vec<(&str, &str)> = Vec::new();
    if !app.search_query().is_empty() {
        hints.push(("Esc", "clear search"));
    }
    hints.push(("f", "filter menu"));
    hints.push(("fo", "owner"));
    hints.push(("fa", "attention"));
    hints.push(("fd", "draft"));

    let mut hint_spans = Vec::new();
    for (idx, (key, label)) in hints.into_iter().enumerate() {
        if idx > 0 {
            hint_spans.push(Span::raw("   "));
        }
        hint_spans.push(Span::styled(
            format!("{key} "),
            Style::default()
                .fg(super::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ));
        hint_spans.push(Span::styled(label, super::theme::muted()));
    }

    let lines = vec![
        Line::from(vec![
            Span::styled(
                "! ",
                Style::default()
                    .fg(super::theme::yellow())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                heading,
                Style::default()
                    .fg(super::theme::white())
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(subtitle, super::theme::muted())),
        Line::raw(""),
        Line::from(hint_spans),
    ];
    let pad = area.height.saturating_sub(lines.len() as u16) / 2;
    let centered = Rect::new(
        area.x,
        area.y + pad,
        area.width,
        area.height.saturating_sub(pad),
    );
    frame.render_widget(
        Paragraph::new(Text::from(lines)).alignment(Alignment::Center),
        centered,
    );
}

pub fn draw(frame: &mut Frame, app: &App) {
    let root = app.content_area(frame.area());
    frame.render_widget(Clear, root);

    let search_active = app.is_search_editing() || !app.search_query().is_empty();

    if app.shows_startup_splash() {
        let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(root);
        draw_startup_splash(frame, app, chunks[0]);
        super::draw_footer_bar(frame, app, chunks[1], None);
    } else if app.pull_requests().is_empty() {
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(root);
        let repo_label = app.repository_label();
        super::draw_top_header(
            frame,
            app,
            chunks[0],
            super::TopView::PullRequests,
            Some((0, 0)),
            Some(&repo_label),
            list_header_right_spans(app),
        );
        let sort_spans = list_panel_sort_spans(app);
        let sort_w = spans_width(&sort_spans);
        let title_budget = (chunks[1].width as usize).saturating_sub(sort_w + 3);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(Line::from(list_panel_title_spans(app, title_budget)))
            .title_top(Line::from(sort_spans).right_aligned())
            .border_style(if app.agent_terminal_focused() {
                super::theme::panel_border(false)
            } else {
                pr_list_border_style()
            });
        let inner = block.inner(chunks[1]);
        frame.render_widget(block, chunks[1]);

        let lines = empty_pr_list_lines(
            app.tick_count(),
            app.pr_owner_filter().is_all(),
            app.show_pr_history(),
        );
        let text_height = lines.len() as u16;
        let pad = inner.height.saturating_sub(text_height) / 2;
        let area = Rect::new(
            inner.x,
            inner.y + pad,
            inner.width,
            inner.height.saturating_sub(pad),
        );
        let paragraph = Paragraph::new(Text::from(lines)).alignment(Alignment::Center);
        frame.render_widget(paragraph, area);
        super::draw_footer_bar(frame, app, chunks[2], None);
    } else {
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(root);
        let visible = app.visible_prs();
        let PrListDerived {
            common_repo,
            stack_connectors,
            visible_pos_by_pr,
        } = cached_pr_list_derived(&visible, app);
        app.ensure_visible_user_colors_cached(&visible);
        let user_colors = app.session_user_colors();

        super::draw_top_header(
            frame,
            app,
            chunks[0],
            super::TopView::PullRequests,
            Some((visible.len(), app.pull_requests().len())),
            common_repo.as_deref(),
            list_header_right_spans(app),
        );

        let list_area = chunks[1];

        let sort_spans = list_panel_sort_spans(app);
        let sort_w = spans_width(&sort_spans);
        let title_budget = (chunks[1].width as usize).saturating_sub(sort_w + 3);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(Line::from(list_panel_title_spans(app, title_budget)))
            .title_top(Line::from(sort_spans).right_aligned())
            .border_style(if app.agent_terminal_focused() {
                super::theme::panel_border(false)
            } else {
                pr_list_border_style()
            });
        let inner = block.inner(list_area);
        frame.render_widget(block, list_area);

        let items_area = if search_active {
            let chunks = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .split(inner);
            let search_line = if app.is_search_editing() {
                Line::from(super::search_input_spans(app))
            } else {
                let mut spans = vec![crate::ui::popup::search_prompt_span()];
                spans.extend(crate::ui::popup::input_spans(app.search_query(), None));
                spans.push(Span::styled("  (Esc: clear)", crate::ui::theme::muted()));
                Line::from(spans)
            };
            frame.render_widget(Paragraph::new(search_line), chunks[0]);
            frame.render_widget(
                Paragraph::new(build_list_separator_line(chunks[1].width)),
                chunks[1],
            );
            chunks[2]
        } else {
            inner
        };

        let list_rows = app.pr_list_rows();
        if list_rows.is_empty() {
            draw_filtered_empty_pr_list(frame, app, items_area);
        } else {
            let selected_detail_pr = (items_area.height >= 12 && app.focused_pr_group().is_none())
                .then(|| app.pull_requests().get(app.selected_index()))
                .flatten();
            let (items_area, detail_area) = if selected_detail_pr.is_some() {
                let split = Layout::vertical([
                    Constraint::Min(0),
                    Constraint::Length(1),
                    Constraint::Length(1),
                ])
                .split(items_area);
                (split[0], Some((split[1], split[2])))
            } else {
                (items_area, None)
            };
            let show_agents = app.has_available_background_agents()
                && visible
                    .iter()
                    .any(|&index| app.background_agent_available(&app.pull_requests()[index]));
            let agent_column_width = if show_agents {
                super::BACKGROUND_AGENT_MARKER.width() + 1
            } else {
                0
            };
            let (row_badges, row_badge_width, columns) = cached_pr_list_columns(
                &visible,
                app,
                items_area.width,
                common_repo.is_none(),
                agent_column_width,
            );
            let flat_rows = list_rows.len() == visible.len();
            let longest_row_width = pr_list_max_row_width_with_flat(
                columns,
                row_badge_width,
                agent_column_width,
                common_repo.is_none(),
                &list_rows,
                items_area.width as usize,
                flat_rows,
            );
            let max_h_scroll = longest_row_width.saturating_sub(items_area.width as usize);
            app.set_list_h_scroll_max(max_h_scroll);
            let h_scroll = app.list_h_scroll().min(max_h_scroll);

            let selected_pos = if flat_rows && app.focused_pr_group().is_none() {
                visible_pos_by_pr.get(&app.selected_index()).copied()
            } else {
                list_rows
                    .iter()
                    .position(|row| app.pr_list_row_selected(row))
            };
            let mut list_state = app.pr_list_state();
            if selected_pos.is_none() {
                *list_state.offset_mut() = 0;
            }
            let (first_visible, last_visible) = pr_list_visible_bounds(
                &list_rows,
                selected_pos,
                list_state.offset(),
                items_area.height as usize,
            );
            *list_state.offset_mut() = first_visible;
            list_state.select(selected_pos);

            let now = time::OffsetDateTime::now_utc();
            let mut row_y = items_area.y;
            let items: Vec<ListItem> = list_rows[first_visible..last_visible]
                .iter()
                .enumerate()
                .map(|(offset, row)| {
                    let position = first_visible + offset;
                    let lines = match row {
                        crate::app::pr_sections::PrListRow::Pr(index) => {
                            let i = *index;
                            if row_y < items_area.bottom() {
                                app.register_click_region(
                                    Rect::new(items_area.x, row_y, items_area.width, 1),
                                    crate::app::screen_links::ClickTarget::PrListPr(i),
                                );
                            }
                            row_y = row_y.saturating_add(1);
                            let pr = &app.pull_requests()[i];
                            let connector = stack_connectors.get(&i).copied().unwrap_or("  ");
                            let badges = visible_pos_by_pr
                                .get(&i)
                                .and_then(|&pos| row_badges.get(pos))
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let selected =
                                app.focused_pr_group().is_none() && i == app.selected_index();
                            let marked = app.marked_prs().contains(&i);
                            let mut lines = build_pr_list_lines_with_badges_at(
                                pr,
                                ListRowContext {
                                    always_show_labels: app.always_show_labels(),
                                    selected,
                                    marked,
                                    is_muted: app.is_muted(pr.number),
                                    show_repo: common_repo.is_none(),
                                    local_mode: app.local_mode(),
                                    author_color: user_colors
                                        .get(&pr.author)
                                        .copied()
                                        .unwrap_or(crate::ui::theme::white()),
                                    user_colors: Some(&*user_colors),
                                    columns,
                                },
                                badges,
                                row_badge_width,
                                if !show_agents {
                                    Span::raw("")
                                } else if app.background_agent_available(pr) {
                                    let state = app.background_agent_state(pr);
                                    Span::styled(
                                        super::background_agent_marker(state),
                                        super::background_agent_style(state),
                                    )
                                } else {
                                    Span::raw("  ")
                                },
                                connector,
                                app.show_pr_history(),
                                app.sort_key(),
                                now,
                            );
                            for line in &mut lines {
                                if !columns.compact {
                                    line.spans.insert(
                                        2,
                                        Span::styled(
                                            connector,
                                            Style::default().fg(crate::ui::theme::cyan()),
                                        ),
                                    );
                                }
                                if let Some(row_style) = pr_row_style(selected, marked) {
                                    line.style = row_style;
                                }
                            }
                            lines
                        }
                        crate::app::pr_sections::PrListRow::Group {
                            name,
                            count,
                            collapsed,
                        } => {
                            let header_y = if position == 0 {
                                row_y
                            } else {
                                row_y.saturating_add(1)
                            };
                            if header_y < items_area.bottom() {
                                app.register_click_region(
                                    Rect::new(items_area.x, header_y, items_area.width, 1),
                                    crate::app::screen_links::ClickTarget::PrListGroup(
                                        name.clone(),
                                    ),
                                );
                            }
                            row_y = row_y.saturating_add(if position == 0 { 1 } else { 2 });
                            let mut header = group_header_line(
                                name,
                                *count,
                                *collapsed,
                                items_area.width as usize,
                            );
                            if app.pr_list_row_selected(row) {
                                header.style = selected_pr_row_style();
                            }
                            if position == 0 {
                                vec![header]
                            } else {
                                vec![Line::default(), header]
                            }
                        }
                    };
                    ListItem::new(
                        lines
                            .into_iter()
                            .map(|line| scroll_list_line_horizontal(line, h_scroll))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect();

            frame.render_widget(List::new(items), items_area);
            if let (Some(pr), Some((sep_area, info_area))) = (selected_detail_pr, detail_area) {
                frame.render_widget(
                    Paragraph::new(build_list_separator_line(sep_area.width)),
                    sep_area,
                );
                frame.render_widget(
                    Paragraph::new(pr_detail_footer_line(pr, info_area.width as usize)),
                    info_area,
                );
            }
            let (total_visual_rows, offset_visual_rows) = if flat_rows {
                (list_rows.len(), first_visible)
            } else {
                (
                    list_rows
                        .iter()
                        .enumerate()
                        .map(|(pos, row)| pr_list_row_height(pos, row))
                        .sum(),
                    list_rows[..first_visible]
                        .iter()
                        .enumerate()
                        .map(|(pos, row)| pr_list_row_height(pos, row))
                        .sum(),
                )
            };
            super::scrollbar::render_border_scrollbar(
                frame,
                list_area,
                total_visual_rows,
                items_area.height as usize,
                offset_visual_rows,
                !app.agent_terminal_focused(),
            );
            super::scrollbar::render_horizontal_scroll_indicators(
                frame,
                list_area,
                h_scroll,
                h_scroll < max_h_scroll,
            );
        }

        super::draw_footer_bar(frame, app, chunks[2], None);
    }

    if app.help_open() {
        super::draw_help(frame, app);
    }

    if app.draft_confirm() {
        super::review_view::draw_draft_confirm(frame, app);
    }

    if app.merge_popup() {
        super::review_view::draw_merge_popup(frame, app);
    }

    if app.close_confirm() {
        super::review_view::draw_close_confirm(frame, app);
    }

    if app.background_agent_stop_confirm().is_some() {
        super::review_view::draw_background_agent_stop_confirm(frame, app);
    }

    if app.list_action_popup() {
        draw_list_action_popup(frame, app);
    }

    if app.label_editor().is_some() {
        super::labels::draw(frame, app);
    }

    if app.owner_filter_popup() {
        draw_owner_filter_popup(frame, app);
    }

    if app.ci_filter_popup() {
        draw_ci_filter_popup(frame, app);
    }

    if app.draft_filter_popup() {
        draw_draft_filter_popup(frame, app);
    }

    if app.attention_filter_popup() {
        draw_attention_filter_popup(frame, app);
    }

    if app.url_input_popup() {
        draw_url_input_popup(frame, app);
    }

    if app.agent_instruction_popup() {
        super::draw_agent_instruction_popup(frame, app);
    }

    super::sections::draw(frame, app);
    super::fetch_remote::draw(frame, app);
}

fn list_action_accent(label: &str) -> Color {
    if label.starts_with("Approve") || label.starts_with("Mark ready") {
        crate::ui::theme::green()
    } else if label.starts_with("Merge") {
        crate::ui::theme::magenta()
    } else if label.starts_with("Close PR") || label.starts_with("Stop background") {
        crate::ui::theme::red()
    } else if label.starts_with("Rerun")
        || label.starts_with("Re-request")
        || label.starts_with("Convert to draft")
        || label.starts_with("Disable Auto")
    {
        crate::ui::theme::yellow()
    } else {
        crate::ui::theme::cyan()
    }
}

pub(crate) fn draw_list_action_popup(frame: &mut Frame, app: &App) {
    let actions = app.available_list_actions();
    let visible_indices = app.list_action_visible_indices();
    let target_summary = app.list_action_target_summary();
    let help = if app.list_action_searching() {
        popup_help(&[
            ("↑/↓", "move"),
            ("Tab", "list"),
            ("Enter", "run"),
            ("Esc", "close"),
        ])
    } else {
        popup_help(&[
            ("j/k", "move"),
            ("/", "search"),
            ("Enter", "run"),
            ("Esc", "close"),
        ])
    };
    let area = app.content_area(frame.area());
    let content_max = actions
        .iter()
        .map(|label| label.width() as u16 + 8)
        .max()
        .unwrap_or(0);
    let popup_w = (help.width() as u16 + 6)
        .max(content_max)
        .max(48)
        .min(area.width.saturating_sub(4));
    let header_rows: u16 = if target_summary.is_some() { 3 } else { 2 };
    let popup_h = (visible_indices.len().max(1) as u16 + header_rows + 2).min(area.height);
    let title = format!(" Actions · {}/{} ", visible_indices.len(), actions.len());
    let popup_area = crate::ui::popup::centered_rect(area, popup_w, popup_h);
    crate::ui::popup::dim_backdrop(frame, area, popup_area);
    let block = crate::ui::popup::popup_block(title, &help, PopupAccent::Info);
    let inner = crate::ui::popup::render_popup_block(frame, popup_area, block);
    if inner.height < 2 || inner.width < 4 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(u16::from(target_summary.is_some())),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(inner);

    if let Some(summary) = target_summary {
        let fitted = truncate_to_width(&summary, chunks[0].width as usize);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(fitted, crate::ui::theme::muted()))),
            chunks[0],
        );
    }

    let search_line = if app.list_action_search().is_empty() && !app.list_action_searching() {
        Line::from(vec![
            crate::ui::popup::search_prompt_span(),
            Span::styled("type / to filter", crate::ui::popup::dim_style()),
        ])
    } else {
        let cursor = app
            .list_action_searching()
            .then(|| app.list_action_search().chars().count());
        let mut spans = vec![crate::ui::popup::search_prompt_span()];
        spans.extend(crate::ui::popup::input_spans(
            app.list_action_search(),
            cursor,
        ));
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(search_line), chunks[1]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(chunks[2].width as usize),
            super::theme::separator(),
        ))),
        chunks[2],
    );

    if visible_indices.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "No matching actions",
                crate::ui::popup::dim_style(),
            )),
            chunks[3],
        );
        return;
    }
    let selected = app.list_action_popup_index();
    let offset = crate::ui::popup::selection_scroll_offset(
        0,
        selected,
        visible_indices.len(),
        chunks[3].height as usize,
    );
    app.set_popup_list_rows(chunks[3].height as usize);
    let items = visible_indices
        .iter()
        .enumerate()
        .skip(offset)
        .take(chunks[3].height as usize)
        .map(|(index, action_index)| {
            let is_selected = index == selected;
            let label = actions[*action_index];
            let accent = list_action_accent(label);
            let marker = selection_marker(is_selected);
            let marker_style = if is_selected {
                Style::default().fg(accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let label_style = if is_selected {
                Style::default().fg(accent).add_modifier(Modifier::BOLD)
            } else if accent == crate::ui::theme::red() {
                Style::default().fg(crate::ui::theme::red())
            } else {
                normal_style()
            };
            let item = ListItem::new(Line::from(vec![
                Span::styled(marker, marker_style),
                Span::styled(label, label_style),
            ]));
            if is_selected {
                item.style(Style::default().bg(crate::ui::theme::selected_row_bg()))
            } else {
                item
            }
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), chunks[3]);
    super::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        visible_indices.len(),
        chunks[3].height as usize,
        offset,
        true,
    );
}

fn draw_url_input_popup(frame: &mut Frame, app: &App) {
    let area = app.content_area(frame.area());
    let popup_w = 70u16.min(area.width.saturating_sub(4));
    let popup_h: u16 = 5;
    let help = popup_help(&[("Enter", "confirm"), ("Esc", "cancel")]);
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        " Open PR ",
        &help,
        PopupAccent::Action,
    );

    let label = Line::from(Span::styled(
        "URL, owner/repo#N, #N, or number:",
        Style::default().fg(crate::ui::theme::dark_gray()),
    ));
    let text = app.url_input_text();
    let cur = app.url_input_cursor();
    let input_line = Line::from(crate::ui::popup::input_spans(text, Some(cur)));

    let chunks = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).split(inner);
    frame.render_widget(Paragraph::new(label), chunks[0]);
    frame.render_widget(Paragraph::new(input_line), chunks[1]);
}

fn draw_owner_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::PrOwnerKind;

    let pending = app.owner_filter_popup_pending();
    let config_filter = app.config_owner_filter();
    let default_label = if config_filter.is_all() {
        "Default (all)".to_string()
    } else {
        let parts = [
            (PrOwnerKind::Requested, "requested"),
            (PrOwnerKind::Mine, "mine"),
            (PrOwnerKind::Involved, "involved"),
            (PrOwnerKind::Other, "other"),
        ]
        .into_iter()
        .filter_map(|(kind, name)| config_filter.0.contains(&kind).then_some(name))
        .collect::<Vec<_>>();
        format!("Default ({})", parts.join(", "))
    };
    let mut options = vec![FilterPopupOption {
        label: default_label,
        color: crate::ui::theme::cyan(),
        active: pending == config_filter,
    }];
    options.extend(App::OWNER_FILTER_OPTIONS.iter().map(|(_, label, kind)| {
        let color = match kind {
            PrOwnerKind::Requested => crate::ui::theme::yellow(),
            PrOwnerKind::Mine => crate::ui::theme::magenta(),
            PrOwnerKind::Involved => super::theme::link(),
            PrOwnerKind::Other => crate::ui::theme::dark_gray(),
        };
        FilterPopupOption {
            label: label.to_string(),
            color,
            active: pending.is_all() || pending.0.contains(kind),
        }
    }));
    let help = popup_help(&[
        ("j/k", "move"),
        ("Enter", "only"),
        ("Space/r/m/i/o", "toggle"),
        ("Esc", "close"),
        ("d", "default"),
        ("a", "all"),
    ]);
    let (scroll, rows) = draw_filter_popup_with_help(
        frame,
        app.content_area(frame.area()),
        " Owner Filter ",
        38,
        &options,
        app.owner_filter_popup_index(),
        app.popup_list_scroll(),
        &help,
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

fn draw_ci_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::CiState;

    let pending = app.ci_filter_popup_pending();
    let options = App::CI_FILTER_OPTIONS
        .iter()
        .map(|(label, state)| {
            let color = match state {
                None => crate::ui::theme::white(),
                Some(CiState::Passed) => crate::ui::theme::green(),
                Some(CiState::Failed) => crate::ui::theme::red(),
                Some(CiState::Pending) => crate::ui::theme::yellow(),
            };
            FilterPopupOption {
                label: (*label).to_string(),
                color,
                active: state.map_or_else(
                    || pending.is_all(),
                    |state| !pending.is_all() && pending.contains(state),
                ),
            }
        })
        .collect::<Vec<_>>();
    let (scroll, rows) = draw_filter_popup(
        frame,
        app.content_area(frame.area()),
        " CI Filter ",
        28,
        &options,
        app.ci_filter_popup_index(),
        true,
        app.popup_list_scroll(),
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

fn draw_draft_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::DraftFilter;

    let current = app.draft_filter();
    let options = App::DRAFT_FILTER_OPTIONS
        .iter()
        .map(|(label, filter)| {
            let color = match filter {
                DraftFilter::All => crate::ui::theme::white(),
                DraftFilter::Open => crate::ui::theme::green(),
                DraftFilter::Draft => crate::ui::theme::dark_gray(),
            };
            FilterPopupOption {
                label: (*label).to_string(),
                color,
                active: current == *filter,
            }
        })
        .collect::<Vec<_>>();
    let (scroll, rows) = draw_filter_popup(
        frame,
        app.content_area(frame.area()),
        " Draft Filter ",
        28,
        &options,
        app.draft_filter_popup_index(),
        false,
        app.popup_list_scroll(),
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

fn draw_attention_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::AttentionFilter;

    let current = app.attention_filter();
    let options = App::ATTENTION_FILTER_OPTIONS
        .iter()
        .map(|(label, filter)| {
            let color = match filter {
                AttentionFilter::All => crate::ui::theme::white(),
                AttentionFilter::Actionable => crate::ui::theme::yellow(),
                AttentionFilter::Ready => crate::ui::theme::green(),
                AttentionFilter::Waiting => crate::ui::theme::blue(),
                AttentionFilter::Parked => crate::ui::theme::dark_gray(),
            };
            FilterPopupOption {
                label: (*label).to_string(),
                color,
                active: current == *filter,
            }
        })
        .collect::<Vec<_>>();
    let (scroll, rows) = draw_filter_popup(
        frame,
        app.content_area(frame.area()),
        " Attention Filter ",
        30,
        &options,
        app.attention_filter_popup_index(),
        false,
        app.popup_list_scroll(),
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

/// Truncates to `max_width` display columns, marking the cut with `…`.
pub(super) fn truncate_to_width(text: &str, max_width: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

    if max_width == 0 {
        return String::new();
    }
    if text.width() <= max_width {
        return text.to_string();
    }

    let mut display = String::new();
    let mut width = 0;
    for ch in text.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + ch_width > max_width.saturating_sub(1) {
            break;
        }
        display.push(ch);
        width += ch_width;
    }
    display.push('…');
    display
}

/// Truncates or right-pads to exactly `width` display columns. `width == 0`
/// leaves the text untouched.
pub(crate) fn fit_to_width(text: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;

    if width == 0 {
        return text.to_string();
    }
    let mut fitted = truncate_to_width(text, width);
    let pad = width.saturating_sub(fitted.width());
    fitted.push_str(&" ".repeat(pad));
    fitted
}

pub(crate) fn build_list_separator_line(width: u16) -> Line<'static> {
    let text = "─".repeat(width.saturating_sub(1) as usize);
    Line::from(Span::styled(text, super::theme::separator()))
}

/// Compact 1-line detail bar pinned at the bottom of the PR list so full titles,
fn pr_detail_status_label(pr: &PullRequest) -> Option<(String, Color)> {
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
fn pr_detail_footer_line(pr: &PullRequest, max_width: usize) -> Line<'static> {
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

fn scroll_list_line_horizontal(line: Line<'static>, offset: usize) -> Line<'static> {
    use unicode_width::UnicodeWidthChar;

    if offset == 0 {
        return line;
    }

    let style = line.style;
    let mut remaining = offset;
    let mut spans = Vec::new();
    for span in line.spans {
        let span_width: usize = span
            .content
            .chars()
            .map(|ch| UnicodeWidthChar::width(ch).unwrap_or(0))
            .sum();
        if remaining >= span_width {
            remaining -= span_width;
            continue;
        }

        if remaining > 0 {
            let mut skipped_width = 0;
            let mut skipped_bytes = 0;
            for ch in span.content.chars() {
                let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
                if skipped_width + char_width > remaining {
                    break;
                }
                skipped_width += char_width;
                skipped_bytes += ch.len_utf8();
            }
            remaining = 0;
            let content = &span.content[skipped_bytes..];
            if !content.is_empty() {
                spans.push(Span::styled(content.to_string(), span.style));
            }
        } else {
            spans.push(span);
        }
    }

    Line::from(spans).style(style)
}

#[cfg(test)]
fn build_pr_list_lines(pr: &crate::types::PullRequest, ctx: ListRowContext) -> Vec<Line<'static>> {
    build_pr_list_lines_with_badges(pr, ctx, &[], 0, Span::raw(""), "  ")
}

#[cfg(test)]
fn build_pr_list_lines_with_badges(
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
fn build_pr_list_lines_with_badges_at(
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

fn stack_connectors(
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
fn label_row_text(name: &str) -> &str {
    match name.split_once('/') {
        Some((prefix, rest)) if !prefix.is_empty() && !rest.is_empty() => rest,
        _ => name,
    }
}

/// Labels are open-ended in a way the other columns are not, so the shortest
/// ones fill the capped column and the rest is reported as a count. The preview
/// pane has them all.
#[cfg(test)]
fn build_pr_label_spans(pr: &crate::types::PullRequest) -> Vec<Span<'static>> {
    build_pr_label_spans_with_priority(pr, &[])
}

fn build_pr_label_spans_with_priority(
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

fn overflow_marker_width(hidden: usize) -> usize {
    2 + hidden.to_string().len()
}

fn comments_group(pr: &crate::types::PullRequest) -> Vec<Span<'static>> {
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

fn assignee_group(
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

fn reviewer_count(pr: &crate::types::PullRequest, state: crate::types::ReviewerState) -> usize {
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
fn review_group(pr: &crate::types::PullRequest, local_mode: bool) -> Vec<Span<'static>> {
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

fn has_diffstat(pr: &crate::types::PullRequest) -> bool {
    pr.additions > 0 || pr.deletions > 0
}

fn additions_group(pr: &crate::types::PullRequest) -> Vec<Span<'static>> {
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

fn deletions_group(pr: &crate::types::PullRequest) -> Vec<Span<'static>> {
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
fn push_column(target: &mut Vec<Span<'static>>, group: Vec<Span<'static>>, width: usize) {
    let group_width = spans_width(&group);
    target.extend(group);
    let pad = width.saturating_sub(group_width);
    if pad > 0 {
        target.push(Span::raw(" ".repeat(pad)));
    }
}

fn creation_age_label_and_color(iso: &str, now: time::OffsetDateTime) -> (String, Color) {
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

fn row_age_label_and_color(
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
fn format_creation_age(iso: &str, now: time::OffsetDateTime) -> String {
    creation_age_label_and_color(iso, now).0
}

#[cfg(test)]
fn creation_age_color(iso: &str, now: time::OffsetDateTime) -> Color {
    creation_age_label_and_color(iso, now).1
}

#[cfg(test)]
fn build_pr_list_suffix_spans(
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
fn build_pr_list_suffix_spans_with_priority_at(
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

fn pr_number_spans(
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

fn owner_shape(pr: &crate::types::PullRequest, is_muted: bool) -> (&'static str, Color) {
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

fn owner_color(pr: &crate::types::PullRequest) -> Color {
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

fn ready_to_merge(pr: &crate::types::PullRequest) -> bool {
    pr.is_ready_to_merge()
}

fn owner_style(color: Color, directly_requested: bool) -> Style {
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

fn pr_title_style(selected: bool, draft: bool) -> Style {
    if selected {
        title_style(true)
    } else if draft {
        Style::default().fg(crate::ui::theme::dark_gray())
    } else {
        title_style(false)
    }
}

#[cfg(test)]
fn list_title_spans(app: &App, visible: &[usize]) -> Vec<Span<'static>> {
    let dim = Style::default().fg(crate::ui::theme::dark_gray());
    let common_repo = common_visible_repo(visible, app.pull_requests());
    let mut spans = vec![Span::styled(
        " rui",
        Style::default().fg(crate::ui::theme::yellow()),
    )];
    if let Some(repo) = common_repo {
        spans.push(Span::styled(
            format!(" {repo}"),
            Style::default().fg(crate::ui::theme::cyan()),
        ));
    }
    spans.push(Span::styled(
        format!(" [{}/{}]", visible.len(), app.pull_requests().len()),
        dim,
    ));
    if let Some(age) = app.pr_list_stale_label() {
        spans.extend(title_field("stale", [(age, crate::ui::theme::yellow())]));
    }
    spans.extend(list_filter_chip_spans(app));
    spans.extend(title_field(
        "sort",
        [(
            format!("{}{}", app.sort_key().label(), app.sort_dir().icon()),
            crate::ui::theme::dark_gray(),
        )],
    ));
    spans
}

fn common_visible_repo(
    visible: &[usize],
    pull_requests: &[crate::types::PullRequest],
) -> Option<String> {
    let first = pull_requests.get(*visible.first()?)?;
    if visible.iter().skip(1).all(|&index| {
        pull_requests
            .get(index)
            .is_some_and(|pr| pr.owner == first.owner && pr.repo == first.repo)
    }) {
        Some(first.full_repo())
    } else {
        None
    }
}

fn row_pr_badges(pr: &PullRequest) -> Vec<(String, Color)> {
    if pr.state != crate::types::PrState::Open {
        return vec![(pr.state.label().to_string(), pr.state.color())];
    }
    Vec::new()
}

fn group_header_line(group: &str, count: usize, collapsed: bool, width: usize) -> Line<'static> {
    let label = format!("  {} {group}", super::icons::group_chevron(collapsed));
    let count = format!("  {count} ");
    let rule = "─".repeat(width.saturating_sub(label.width() + count.width()));

    Line::from(vec![
        Span::styled(
            label,
            Style::default()
                .fg(crate::ui::theme::text_body())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(count, crate::ui::theme::muted()),
        Span::styled(rule, crate::ui::theme::separator()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{
        ChecksState, PrLabel, PullRequest, ReviewState, ReviewerInfo, ReviewerState,
    };

    #[test]
    fn pr_history_badges_distinguish_merged_and_closed() {
        let mut pr = make_pr();
        for (state, label, color) in [
            (
                crate::types::PrState::Merged,
                "merged",
                crate::ui::theme::magenta(),
            ),
            (
                crate::types::PrState::Closed,
                "closed",
                crate::ui::theme::red(),
            ),
        ] {
            pr.state = state;
            assert_eq!(row_pr_badges(&pr), vec![(label.to_string(), color)]);
        }
    }

    #[test]
    fn merged_and_closed_prs_use_state_icons_and_hide_conflict_marker() {
        let mut merged = make_pr();
        merged.state = crate::types::PrState::Merged;
        merged.auto_merge_enabled = false;
        merged.draft = false;
        merged.conflicting = true;

        let (_, merged_color) = owner_shape(&merged, false);
        assert_eq!(merged_color, crate::ui::theme::magenta());

        let merged_lines = build_pr_list_lines(
            &merged,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );
        let merged_text: String = merged_lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(
            !merged_text.contains(super::super::icons::conflict_marker().trim()),
            "merged PR must not show conflict marker: {merged_text}"
        );

        let mut closed_draft = make_pr();
        closed_draft.state = crate::types::PrState::Closed;
        closed_draft.draft = true;
        closed_draft.conflicting = true;

        let (_, closed_color) = owner_shape(&closed_draft, false);
        assert_eq!(closed_color, crate::ui::theme::red());
    }

    #[test]
    fn pr_list_border_matches_focused_review_border_tone() {
        assert_eq!(
            pr_list_border_style().fg,
            Some(crate::ui::theme::border_focused())
        );
    }

    #[test]
    fn list_action_accent_highlights_destructive_and_positive_actions() {
        assert_eq!(list_action_accent("Approve PR"), crate::ui::theme::green());
        assert_eq!(
            list_action_accent("Mark ready for review"),
            crate::ui::theme::green()
        );
        assert_eq!(
            list_action_accent("Merge / enable auto-merge"),
            crate::ui::theme::magenta()
        );
        assert_eq!(
            list_action_accent("Close PR (delete branch)"),
            crate::ui::theme::red()
        );
        assert_eq!(
            list_action_accent("Stop background Agent"),
            crate::ui::theme::red()
        );
        assert_eq!(
            list_action_accent("Rerun failed CI"),
            crate::ui::theme::yellow()
        );
    }

    #[test]
    fn filtered_empty_pr_list_renders_guidance_and_filter_hints() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_pull_requests_for_test(vec![make_pr()]);
        let mut terminal = Terminal::new(TestBackend::new(90, 12)).unwrap();
        terminal
            .draw(|frame| draw_filtered_empty_pr_list(frame, &app, frame.area()))
            .unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("No pull requests match the active filters"));
        assert!(rendered.contains("1 pull request(s) hidden"));
        assert!(rendered.contains("filter menu"));
    }

    #[test]
    fn selected_pr_row_uses_a_subtle_neutral_background() {
        assert_eq!(
            selected_pr_row_style().bg,
            Some(crate::ui::theme::selected_row_bg())
        );
    }

    #[test]
    fn folded_group_header_line_points_right() {
        let line = group_header_line("Later", 13, true, 20);

        assert_eq!(flatten_line(&line), "  ▸ Later  13 ──────");
    }

    #[test]
    fn group_header_line_fills_the_width_with_a_separator_rule() {
        let line = group_header_line("Later", 13, false, 20);

        assert_eq!(flatten_line(&line), "  ▾ Later  13 ──────");
        assert_eq!(line.width(), 20);
        assert_eq!(line.spans[0].style.fg, Some(crate::ui::theme::text_body()));
        assert_eq!(line.spans[1].style.fg, Some(crate::ui::theme::text_muted()));
        assert_eq!(line.spans[2].style, crate::ui::theme::separator());
    }

    #[test]
    fn row_badges_stay_before_padding_for_other_rows() {
        let mut pr = make_pr();
        pr.title = "Title".into();
        for title_width in [0, 5] {
            let lines = build_pr_list_lines_with_badges(
                &pr,
                ListRowContext {
                    always_show_labels: &[],
                    selected: false,
                    marked: false,
                    is_muted: false,
                    show_repo: false,
                    local_mode: false,
                    author_color: crate::ui::theme::cyan(),
                    user_colors: None,
                    columns: PrListColumns {
                        title: title_width,
                        compact: true,
                        ..PrListColumns::default()
                    },
                },
                &[("mute? 90%".to_string(), crate::ui::theme::yellow())],
                40,
                Span::raw(""),
                "  ",
            );
            let text = flatten_line(&lines[0]);
            if title_width == 0 {
                assert!(!text.contains("Title"));
            } else {
                assert!(text.contains("Title  mute? 90%"), "{text}");
            }
        }
    }

    #[test]
    fn title_field_separates_multiple_values_with_commas() {
        let spans = title_field(
            "owner",
            [
                ("requested".to_string(), crate::ui::theme::yellow()),
                ("mine".to_string(), crate::ui::theme::magenta()),
            ],
        );

        assert_eq!(
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            " │ owner: requested, mine"
        );
        assert_eq!(spans[2].style.fg, Some(crate::ui::theme::yellow()));
        assert_eq!(spans[4].style.fg, Some(crate::ui::theme::magenta()));
    }

    #[test]
    fn startup_splash_names_the_repo_while_the_list_is_still_loading() {
        let lines = startup_splash_lines(0, "owner/repo", "◦", 24, 80);
        let rendered = lines
            .iter()
            .map(flatten_line)
            .collect::<Vec<_>>()
            .join("\n");

        assert_eq!(lines.len(), 8);
        assert_eq!(lines[0].width(), 31);
        assert_eq!(lines[4].width(), 31);
        assert!(flatten_line(&lines[4]).contains('━'));
        assert!(flatten_line(&lines[4]).contains('─'));
        assert!(
            lines[0..4]
                .iter()
                .flat_map(|line| line.spans.iter())
                .any(|span| span.style.fg == Some(crate::ui::theme::cyan()))
        );
        assert!(rendered.contains("owner/repo"));
        assert!(rendered.contains("◦ fetching pull requests"));
        assert!(!rendered.contains("All clear"));
    }

    #[test]
    fn startup_splash_drops_the_wordmark_when_the_terminal_is_short() {
        let lines = startup_splash_lines(0, "owner/repo", "◦", 7, 80);
        let rendered = lines
            .iter()
            .map(flatten_line)
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains("rui"));
        assert!(rendered.contains("owner/repo"));
        assert!(rendered.contains("fetching pull requests"));
        assert!(!rendered.contains('━'));
        assert!(!rendered.contains('▄'));
    }

    #[test]
    fn startup_splash_falls_back_to_mascot_only_when_narrow() {
        let lines = startup_splash_lines(0, "owner/repo", "◦", 12, 24);
        let rendered = lines
            .iter()
            .map(flatten_line)
            .collect::<Vec<_>>()
            .join("\n");

        assert_eq!(lines[0].width(), 11);
        assert!(rendered.contains("rui"));
        assert!(rendered.contains("owner/repo"));
        assert!(rendered.contains("fetching pull requests"));
        assert!(!rendered.contains('━'));
    }

    #[test]
    fn startup_splash_moves_the_underline_with_the_tick() {
        let resting = startup_splash_lines(0, "owner/repo", "◦", 24, 80);
        let advanced = startup_splash_lines(2, "owner/repo", "◦", 24, 80);
        let resting_underline = flatten_line(&resting[4]);
        let advanced_underline = flatten_line(&advanced[4]);

        assert!(resting_underline.starts_with('━'));
        assert_ne!(resting_underline, advanced_underline);
        assert!(advanced_underline.contains('━'));
        assert!(advanced_underline.contains('─'));
    }

    #[test]
    fn list_draws_the_startup_splash_only_while_the_pr_list_is_empty() {
        use ratatui::{Terminal, backend::TestBackend};

        let repo = crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        };
        let loading = App::new_test(repo);
        assert!(loading.is_loading());
        assert!(loading.pull_requests().is_empty());

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &loading)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("owner/repo"));
        assert!(rendered.contains("fetching pull requests"));
        assert!(rendered.contains('━'));
        assert!(rendered.contains('▄'));
        assert!(!rendered.contains("All clear"));
    }

    #[test]
    fn empty_list_title_still_shows_count_and_sort() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });

        let title = Line::from(list_title_spans(&app, &[]));

        assert_eq!(
            flatten_line(&title),
            " rui [0/0] │  Muted  │ sort: updated↓"
        );
    }

    #[test]
    fn empty_pr_list_guides_user_when_default_owner_filter_is_active() {
        let involved_text = empty_pr_list_lines(0, false, false)
            .iter()
            .map(flatten_line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(involved_text.contains("All clear! No review requests."));
        assert!(involved_text.contains("fo all open PRs"));
        assert!(involved_text.contains("fh history"));
        assert!(involved_text.contains("O open by URL"));

        let all_text = empty_pr_list_lines(0, true, false)
            .iter()
            .map(flatten_line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all_text.contains("No open pull requests."));
        assert!(all_text.contains("O open by URL"));
    }

    #[test]
    fn pr_detail_footer_translates_key_status_glyphs_into_words() {
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.title = "Add intuitive status labels".to_string();
        pr.head_ref_name = "feat/status".to_string();
        pr.base_ref_name = "main".to_string();
        pr.status_hydrated = true;
        pr.checks_state = crate::types::ChecksState::Failure;

        let line = flatten_line(&pr_detail_footer_line(&pr, 120));
        assert!(line.contains("CI failed"), "got {line:?}");
        assert!(line.contains("main ← feat/status"), "got {line:?}");

        pr.checks_state = crate::types::ChecksState::Success;
        pr.directly_requested = true;
        let requested_line = flatten_line(&pr_detail_footer_line(&pr, 120));
        assert!(
            requested_line.contains("review requested"),
            "got {requested_line:?}"
        );

        pr.directly_requested = false;
        pr.merge_state_status = Some("CLEAN".to_string());
        pr.unresolved_threads_hydrated = true;
        let ready_line = flatten_line(&pr_detail_footer_line(&pr, 120));
        assert!(ready_line.contains("ready to merge"), "got {ready_line:?}");
    }

    #[test]
    fn filter_popup_scrolls_the_selected_option_into_a_short_viewport() {
        assert_eq!(selection_scroll_offset(0, 4, 5, 2), 3);
        assert_eq!(selection_scroll_offset(3, 3, 5, 2), 3);
        assert_eq!(selection_scroll_offset(3, 2, 5, 2), 2);
        assert_eq!(selection_scroll_offset(0, 0, 0, 0), 0);
    }

    #[test]
    fn filter_popup_draws_without_panicking_in_a_short_viewport() {
        use ratatui::{Terminal, backend::TestBackend};

        let options = (0..5)
            .map(|index| FilterPopupOption {
                label: format!("Option {index}"),
                color: crate::ui::theme::white(),
                active: index == 4,
            })
            .collect::<Vec<_>>();

        for height in [1, 2, 3] {
            let mut terminal = Terminal::new(TestBackend::new(30, height)).unwrap();
            terminal
                .draw(|frame| {
                    draw_filter_popup(frame, frame.area(), " Filter ", 28, &options, 4, false, 0);
                })
                .unwrap();
            if height == 3 {
                let rendered = (0..30)
                    .map(|x| terminal.backend().buffer().cell((x, 1)).unwrap().symbol())
                    .collect::<String>();
                assert!(rendered.contains("Option 4"));
            }
        }
    }

    #[test]
    fn filter_popup_keeps_the_full_keyboard_help_visible() {
        use ratatui::{Terminal, backend::TestBackend};

        let options = vec![FilterPopupOption {
            label: "All".to_string(),
            color: crate::ui::theme::white(),
            active: true,
        }];
        let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();
        terminal
            .draw(|frame| {
                draw_filter_popup(frame, frame.area(), " CI Filter ", 28, &options, 0, true, 0);
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rendered = (0..8)
            .flat_map(|y| (0..80).map(move |x| buffer.cell((x, y)).unwrap().symbol()))
            .collect::<String>();
        assert!(rendered.contains("j/k move │ Space toggle │ Enter apply │ Esc cancel"));
    }

    #[test]
    fn owner_filter_default_uses_commas_between_multiple_values() {
        use ratatui::{Terminal, backend::TestBackend};

        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut terminal = Terminal::new(TestBackend::new(70, 12)).unwrap();
        terminal
            .draw(|frame| draw_owner_filter_popup(frame, &app))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let rendered = (0..12)
            .flat_map(|y| (0..70).map(move |x| buffer.cell((x, y)).unwrap().symbol()))
            .collect::<String>();
        assert!(rendered.contains("Default (requested, mine, involved)"));
    }

    fn creation_age_stamp() -> String {
        format_creation_age(&make_pr().created_at, time::OffsetDateTime::now_utc())
    }

    #[test]
    fn creation_age_color_moves_toward_red_for_older_prs() {
        let now = time::OffsetDateTime::now_utc();
        for (days, expected) in [
            (0, crate::ui::theme::dark_gray()),
            (3, crate::ui::theme::yellow()),
            (7, Color::Rgb(255, 160, 102)),
            (14, crate::ui::theme::red()),
            (100, crate::ui::theme::red()),
        ] {
            let mut pr = make_pr();
            pr.created_at = (now - time::Duration::days(days))
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap();
            pr.updated_at = now
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap();
            let suffix = build_pr_list_suffix_spans(
                &pr,
                crate::ui::theme::cyan(),
                None,
                PrListColumns::default(),
                false,
            );
            assert_eq!(suffix[0].style.fg, Some(expected), "{days} days");
        }
    }

    #[test]
    fn creation_age_color_changes_at_day_boundaries_and_handles_missing_dates() {
        let now = time::OffsetDateTime::now_utc();
        for (seconds, expected) in [
            (-86400, crate::ui::theme::dark_gray()),
            (3 * 86400 - 1, crate::ui::theme::dark_gray()),
            (3 * 86400, crate::ui::theme::yellow()),
            (7 * 86400 - 1, crate::ui::theme::yellow()),
            (7 * 86400, Color::Rgb(255, 160, 102)),
            (14 * 86400 - 1, Color::Rgb(255, 160, 102)),
            (14 * 86400, crate::ui::theme::red()),
        ] {
            let created = (now - time::Duration::seconds(seconds))
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap();
            assert_eq!(creation_age_color(&created, now), expected);
        }
        for iso in ["", "invalid"] {
            assert_eq!(creation_age_color(iso, now), crate::ui::theme::dark_gray());
        }
    }

    #[test]
    fn creation_age_column_keeps_the_author_close_and_aligned() {
        let now = time::OffsetDateTime::now_utc();
        for days in [1, 10, 100] {
            let mut pr = make_pr();
            pr.created_at = (now - time::Duration::days(days))
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap();
            let suffix = build_pr_list_suffix_spans(
                &pr,
                crate::ui::theme::cyan(),
                None,
                PrListColumns::default(),
                false,
            );
            let text: String = suffix.iter().map(|span| span.content.as_ref()).collect();
            assert!(text.contains(&format!("{days}d ago")), "{text}");
            assert_eq!(text.find("@alice"), Some(12), "{text}");
        }
    }

    #[test]
    fn creation_age_uses_whole_minutes_hours_and_days() {
        let now = time::OffsetDateTime::parse(
            "2026-10-03T12:00:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        for (seconds, expected) in [
            (0, "just now"),
            (59, "just now"),
            (60, "1m ago"),
            (3599, "59m ago"),
            (3600, "1h ago"),
            (86399, "23h ago"),
            (86400, "1d ago"),
            (172800, "2d ago"),
            (-60, "just now"),
        ] {
            let created = (now - time::Duration::seconds(seconds))
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap();
            assert_eq!(format_creation_age(&created, now), expected);
        }
        assert_eq!(
            format_creation_age("2026-10-03T20:00:00+09:00", now),
            "1h ago"
        );
        assert_eq!(format_creation_age("", now), "");
        assert_eq!(format_creation_age("invalid", now), "invalid");
    }

    #[test]
    fn pr_history_row_age_tracks_sort_key_and_mutes_closed_prs() {
        let now = time::OffsetDateTime::parse(
            "2026-12-13T12:00:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        let mut pr = make_pr();
        pr.state = crate::types::PrState::Closed;
        pr.created_at = "2026-10-07T12:00:00Z".to_string();
        pr.updated_at = "2026-12-12T12:00:00Z".to_string();

        // History mode sorted by updated uses closed_at when present on closed/merged PRs
        // so post-close bot events don't masquerade as recent updates.
        pr.closed_at = Some("2026-10-08T12:00:00Z".to_string());
        assert_eq!(
            row_age_label_and_color(&pr, true, crate::types::SortKey::Updated, now),
            ("66d ago".to_string(), crate::ui::theme::dark_gray())
        );
        // Without closed_at, history mode falls back to updated_at.
        pr.closed_at = None;
        assert_eq!(
            row_age_label_and_color(&pr, true, crate::types::SortKey::Updated, now),
            ("1d ago".to_string(), crate::ui::theme::dark_gray())
        );
        // History mode sorted by created shows created_at and muted color for closed PRs.
        assert_eq!(
            row_age_label_and_color(&pr, true, crate::types::SortKey::Created, now),
            ("67d ago".to_string(), crate::ui::theme::dark_gray())
        );
        // Open PRs in history mode keep age severity coloring.
        pr.state = crate::types::PrState::Open;
        assert_eq!(
            row_age_label_and_color(&pr, true, crate::types::SortKey::Created, now),
            ("67d ago".to_string(), crate::ui::theme::red())
        );
        // Non-history mode continues to show creation age regardless of sort key.
        assert_eq!(
            row_age_label_and_color(&pr, false, crate::types::SortKey::Updated, now),
            ("67d ago".to_string(), crate::ui::theme::red())
        );
    }

    fn make_pr() -> PullRequest {
        PullRequest {
            owner: "example-org".to_string(),
            repo: "example-app".to_string(),
            number: 10420,
            title: "add(api,worker): update scheduler".to_string(),
            body: String::new(),
            author: "alice".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: "2026-03-07T09:00:00Z".to_string(),
            updated_at: "2026-03-07T10:14:00Z".to_string(),
            closed_at: None,
            checks_state: ChecksState::Failure,
            status_hydrated: true,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: ReviewState::Mine,
            draft: false,
            reviewers: vec![
                ReviewerInfo {
                    login: "bob".to_string(),
                    state: ReviewerState::ChangesRequested,
                    is_bot: false,
                    is_team: false,
                },
                ReviewerInfo {
                    login: "carol".to_string(),
                    state: ReviewerState::Commented,
                    is_bot: false,
                    is_team: false,
                },
            ],
            check_runs: Vec::new(),
            head_ref_name: String::new(),
            head_oid: String::new(),
            base_ref_name: String::new(),
            stacked_base_ref_name: String::new(),
            stack_number: None,
            stack_size: None,
            stack_position: None,
            additions: 128,
            deletions: 42,
            changed_files: 7,
            directly_requested: true,
            assignees: vec![
                "alice".to_string(),
                "frontend".to_string(),
                "backend".to_string(),
            ],
            conflicting: false,
            review_decision: Some("CHANGES_REQUESTED".to_string()),
            merge_state_status: Some("BEHIND".to_string()),
            comment_count: 13,
            commit_count: 4,
            review_thread_count: 5,
            unresolved_review_thread_count: 2,
            unresolved_threads_hydrated: true,
            merge_queue_position: Some(3),
            merge_queue_state: Some("QUEUED".to_string()),
            auto_merge_enabled: false,
            required_approving_review_count: 0,
            requires_code_owner_reviews: false,
            reactions: Default::default(),
        }
    }

    /// The label cells of a row's label column, marker excluded.
    fn label_texts<'a>(spans: &'a [Span<'a>]) -> Vec<&'a str> {
        spans
            .iter()
            .map(|span| span.content.trim_start())
            .filter(|text| text.starts_with('['))
            .collect()
    }

    fn flatten_line(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>()
    }

    #[test]
    fn scroll_list_line_horizontal_keeps_the_selected_row_background() {
        let line = Line::from("abcdef").style(selected_pr_row_style());

        assert_eq!(
            scroll_list_line_horizontal(line, 2).style,
            selected_pr_row_style()
        );
    }

    #[test]
    fn scroll_list_line_horizontal_uses_display_width() {
        let line = Line::from(vec![
            Span::styled("ab", Style::default().fg(crate::ui::theme::red())),
            Span::styled("あcd", Style::default().fg(crate::ui::theme::blue())),
        ]);

        let scrolled = scroll_list_line_horizontal(line, 4);

        assert_eq!(flatten_line(&scrolled), "cd");
        assert_eq!(scrolled.spans[0].style.fg, Some(crate::ui::theme::blue()));
    }

    /// Display column where `needle` starts in the rendered row.
    fn span_offset(line: &Line<'_>, needle: &str) -> usize {
        use unicode_width::UnicodeWidthStr;

        let row = flatten_line(line);
        let at = row
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} not found in row"));
        row[..at].width()
    }

    #[test]
    fn rows_start_each_element_at_the_same_column() {
        let mut short = make_pr();
        short.owner = "org".to_string();
        short.repo = "app".to_string();
        short.number = 7;
        short.title = "fix typo".to_string();
        short.author = "bo".to_string();

        // Elements that only some rows carry must not shift the rest.
        short.assignees = vec!["alice".to_string()];
        short.unresolved_review_thread_count = 0;
        short.reviewers = Vec::new();

        let mut long = make_pr();
        long.title = "日本語のタイトルはとても長くなることがある".to_string();
        long.author = "alexandra".to_string();
        long.reviewers = vec![
            ReviewerInfo {
                login: "carol".to_string(),
                state: ReviewerState::Approved,
                is_bot: false,
                is_team: false,
            },
            ReviewerInfo {
                login: "dave".to_string(),
                state: ReviewerState::Pending,
                is_bot: false,
                is_team: false,
            },
        ];
        long.required_approving_review_count = 2;
        long.requires_code_owner_reviews = true;

        let prs = vec![short, long];
        let columns = pr_list_columns(&[0, 1], &prs, 200, true, false);

        let rows: Vec<Line<'static>> = prs
            .iter()
            .map(|pr| {
                build_pr_list_lines(
                    pr,
                    ListRowContext {
                        always_show_labels: &[],
                        selected: false,
                        marked: false,
                        is_muted: false,
                        show_repo: true,
                        local_mode: false,
                        author_color: crate::ui::theme::cyan(),
                        user_colors: None,
                        columns,
                    },
                )
                .remove(0)
            })
            .collect();

        for needle in ["#", &creation_age_stamp(), "@"] {
            assert_eq!(
                span_offset(&rows[0], needle),
                span_offset(&rows[1], needle),
                "column for {needle} should match"
            );
        }
    }

    #[test]
    fn rows_align_additions_and_deletions_as_separate_columns() {
        let mut small = make_pr();
        small.additions = 7;
        small.deletions = 2;
        let mut large = make_pr();
        large.additions = 229;
        large.deletions = 1258;

        let prs = vec![small, large];
        let columns = pr_list_columns(&[0, 1], &prs, 200, true, false);

        let starts: Vec<(usize, usize)> = prs
            .iter()
            .map(|pr| {
                let row = build_pr_list_lines(
                    pr,
                    ListRowContext {
                        always_show_labels: &[],
                        selected: false,
                        marked: false,
                        is_muted: false,
                        show_repo: true,
                        local_mode: false,
                        author_color: crate::ui::theme::cyan(),
                        user_colors: None,
                        columns,
                    },
                )
                .remove(0);
                (
                    span_offset(&row, &format!("+{}", pr.additions)),
                    span_offset(&row, &format!("-{}", pr.deletions)),
                )
            })
            .collect();

        assert_eq!(starts[0], starts[1]);
    }

    #[test]
    fn parse_conventional_title_splits_type_scope_and_subject() {
        let parsed = parse_conventional_title("feat(catalog-api)!: 検索条件を直す")
            .expect("conventional title");

        assert_eq!(parsed.kind, "feat");
        assert_eq!(parsed.scope, Some("catalog-api"));
        assert!(parsed.breaking);
        assert_eq!(parsed.subject, "検索条件を直す");

        let plain = parse_conventional_title("chore: bump deps").expect("scopeless title");
        assert_eq!(plain.kind, "chore");
        assert_eq!(plain.scope, None);

        // Prose that merely contains a colon is not a conventional title.
        assert!(parse_conventional_title("リンターに require: 説明を入れる").is_none());
        assert!(parse_conventional_title("fix(: broken scope").is_none());
        assert!(parse_conventional_title("no colon here").is_none());
    }

    #[test]
    fn commit_type_renders_literal_kind_and_breaking_mark() {
        let label = |title: &str| {
            commit_type_text(&parse_conventional_title(title).expect("conventional title"))
        };

        assert_eq!(label("feat(x): y"), "feat");
        assert_eq!(label("fix(x): y"), "fix");
        assert_eq!(label("hotfix: y"), "hotfix");
        assert_eq!(label("refactor(x): y"), "refactor");
        assert_eq!(label("chore(x): y"), "chore");
        assert_eq!(label("wat(x): y"), "wat");
        assert_eq!(label("feat(x)!: y"), "feat!");
        assert_eq!(label("fix!: y"), "fix!");

        assert_eq!(commit_type_color("feat"), crate::ui::theme::green());
        assert_eq!(commit_type_color("fix"), crate::ui::theme::red());
        assert_eq!(commit_type_color("Fix"), crate::ui::theme::red());
        assert_eq!(commit_type_color("refactor"), crate::ui::theme::blue());
        assert_eq!(commit_type_color("chore"), crate::ui::theme::dark_gray());
        assert_eq!(commit_type_color("wat"), crate::ui::theme::dark_gray());

        // Breaking changes append `!` and shout in red bold.
        let breaking = parse_conventional_title("feat(x)!: y").expect("conventional title");
        assert_eq!(commit_type_text(&breaking), "feat!");
        assert_eq!(
            commit_type_style(&breaking).fg,
            Some(crate::ui::theme::red())
        );
        assert!(
            commit_type_style(&breaking)
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    #[test]
    fn rows_move_the_conventional_prefix_into_its_own_columns() {
        let mut feature = make_pr();
        feature.title = "feat(catalog-api): 検索設定を足す".to_string();
        let mut fix = make_pr();
        fix.title = "fix(auth): ログインを直す".to_string();
        let mut refactor = make_pr();
        refactor.title = "refactor: 処理を整理する".to_string();
        let mut plain = make_pr();
        plain.title = "linter に説明コメント必須を入れる".to_string();

        let prs = vec![feature, fix, refactor, plain];
        let columns = pr_list_columns(&[0, 1, 2, 3], &prs, 200, true, false);
        assert_eq!(columns.commit_type, "refactor".len());
        assert_eq!(columns.scope, "catalog-api".len());

        let rows: Vec<Line<'static>> = prs
            .iter()
            .map(|pr| {
                build_pr_list_lines(
                    pr,
                    ListRowContext {
                        always_show_labels: &[],
                        selected: false,
                        marked: false,
                        is_muted: false,
                        show_repo: true,
                        local_mode: false,
                        author_color: crate::ui::theme::cyan(),
                        user_colors: None,
                        columns,
                    },
                )
                .remove(0)
            })
            .collect();

        let feature_row = flatten_line(&rows[0]);
        assert!(!feature_row.contains("feat(catalog-api):"));
        assert!(feature_row.contains("feat"));
        assert!(feature_row.contains("catalog-api"));
        assert!(feature_row.contains("検索設定を足す"));

        let fix_row = flatten_line(&rows[1]);
        assert!(fix_row.contains("fix"));
        assert!(fix_row.contains("auth"));

        let refactor_row = flatten_line(&rows[2]);
        assert!(refactor_row.contains("refactor"));

        // Scopes align vertically even when commit types have different lengths.
        assert_eq!(
            span_offset(&rows[0], "catalog-api"),
            span_offset(&rows[1], "auth"),
        );

        // Subjects align vertically across typed, scopeless, and plain titles.
        assert!(rows[3].spans.iter().any(|span| {
            span.content.contains("linter に説明コメント必須を入れる")
        }));
        let subject_col = span_offset(&rows[0], "検索設定を足す");
        assert_eq!(subject_col, span_offset(&rows[1], "ログインを直す"));
        assert_eq!(subject_col, span_offset(&rows[2], "処理を整理する"));
        assert_eq!(subject_col, span_offset(&rows[3], "linter"));
    }

    fn review_badge(pr: &PullRequest) -> String {
        review_group(pr, false)
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>()
            .trim()
            .to_string()
    }

    #[test]
    fn review_badge_reports_the_state_that_blocks_the_pr_first() {
        let mut pr = make_pr();
        pr.reviewers = vec![
            ReviewerInfo {
                login: "bob".to_string(),
                state: ReviewerState::ChangesRequested,
                is_bot: false,
                is_team: false,
            },
            ReviewerInfo {
                login: "carol".to_string(),
                state: ReviewerState::Approved,
                is_bot: false,
                is_team: false,
            },
        ];
        pr.required_approving_review_count = 1;

        // An approval does not clear a change request, so the row must not read
        // as approved.
        assert_eq!(review_badge(&pr), "✗ changes 1");
    }

    #[test]
    fn review_badge_waits_for_code_owners_even_when_the_approval_count_is_met() {
        let mut pr = make_pr();
        pr.reviewers = vec![
            ReviewerInfo {
                login: "carol".to_string(),
                state: ReviewerState::Approved,
                is_bot: false,
                is_team: false,
            },
            ReviewerInfo {
                login: "dave".to_string(),
                state: ReviewerState::Approved,
                is_bot: false,
                is_team: false,
            },
        ];
        pr.required_approving_review_count = 2;
        pr.requires_code_owner_reviews = true;
        // GitHub still gates the PR: the two approvals are not from code owners.
        pr.review_decision = Some("REVIEW_REQUIRED".to_string());

        assert_eq!(review_badge(&pr), "○ needs CO");
    }

    #[test]
    fn review_badge_keeps_counting_when_review_is_required_without_code_owners() {
        let mut pr = make_pr();
        pr.reviewers = vec![ReviewerInfo {
            login: "carol".to_string(),
            state: ReviewerState::Approved,
            is_bot: false,
            is_team: false,
        }];
        pr.required_approving_review_count = 2;
        pr.requires_code_owner_reviews = false;
        pr.review_decision = Some("REVIEW_REQUIRED".to_string());

        assert_eq!(review_badge(&pr), "○ 1/2");
    }

    #[test]
    fn review_badge_reports_a_change_request_github_knows_about_but_reviewers_do_not_show() {
        let mut pr = make_pr();
        // A dismissed-then-restored reviewer can leave the decision without a
        // matching reviewer row.
        pr.reviewers = Vec::new();
        pr.required_approving_review_count = 0;
        pr.requires_code_owner_reviews = false;
        pr.review_decision = Some("CHANGES_REQUESTED".to_string());

        assert_eq!(review_badge(&pr), "✗ changes");
    }

    #[test]
    fn review_badge_is_absent_in_local_mode() {
        // A local worktree review has no reviewers, no decision and no PR.
        assert!(review_group(&make_pr(), true).is_empty());
        assert_eq!(
            pr_list_columns(&[0], &[make_pr()], 200, false, true).review,
            0
        );
    }

    #[test]
    fn review_badge_does_not_hide_an_approval_behind_a_non_gating_change_request() {
        let mut pr = make_pr();
        // A reviewer outside the protection rule can leave a change request
        // standing on a PR GitHub reports as mergeable.
        pr.reviewers = vec![ReviewerInfo {
            login: "bob".to_string(),
            state: ReviewerState::ChangesRequested,
            is_bot: false,
            is_team: false,
        }];
        pr.required_approving_review_count = 0;
        pr.requires_code_owner_reviews = false;
        pr.review_decision = Some("APPROVED".to_string());

        assert_eq!(review_badge(&pr), "✓ approved");
    }

    #[test]
    fn review_badge_still_reports_a_change_request_without_a_decision() {
        let mut pr = make_pr();
        pr.reviewers = vec![ReviewerInfo {
            login: "bob".to_string(),
            state: ReviewerState::ChangesRequested,
            is_bot: false,
            is_team: false,
        }];
        pr.required_approving_review_count = 0;
        pr.requires_code_owner_reviews = false;
        pr.review_decision = None;

        assert_eq!(review_badge(&pr), "✗ changes 1");
    }

    #[test]
    fn review_badge_reports_a_required_review_with_no_count_to_show() {
        let mut pr = make_pr();
        pr.reviewers = Vec::new();
        pr.required_approving_review_count = 0;
        pr.requires_code_owner_reviews = false;
        pr.review_decision = Some("REVIEW_REQUIRED".to_string());

        assert_eq!(review_badge(&pr), "○ required");
    }

    #[test]
    fn review_badge_covers_every_review_state_in_one_column() {
        let approved = |reviewers: Vec<ReviewerInfo>, required: u64| {
            let mut pr = make_pr();
            pr.reviewers = reviewers;
            pr.required_approving_review_count = required;
            pr.requires_code_owner_reviews = false;
            pr.review_decision = None;
            pr
        };
        let reviewer = |state| ReviewerInfo {
            login: "carol".to_string(),
            state,
            is_bot: false,
            is_team: false,
        };

        assert_eq!(
            review_badge(&approved(vec![reviewer(ReviewerState::Approved)], 1)),
            "✓ approved"
        );
        assert_eq!(
            review_badge(&approved(vec![reviewer(ReviewerState::Approved)], 0)),
            "✓ approved"
        );
        assert_eq!(
            review_badge(&approved(vec![reviewer(ReviewerState::Pending)], 2)),
            "○ 0/2"
        );
        assert_eq!(
            review_badge(&approved(vec![reviewer(ReviewerState::Pending)], 0)),
            "○ pending 1"
        );
        assert_eq!(review_badge(&approved(Vec::new(), 0)), "—");
    }

    #[test]
    fn review_badge_appends_codeowners_instead_of_taking_its_own_column() {
        let mut pr = make_pr();
        pr.reviewers = vec![ReviewerInfo {
            login: "carol".to_string(),
            state: ReviewerState::Approved,
            is_bot: false,
            is_team: false,
        }];
        pr.required_approving_review_count = 2;
        pr.requires_code_owner_reviews = true;
        pr.review_decision = Some("REVIEW_REQUIRED".to_string());

        assert_eq!(review_badge(&pr), "○ 1/2 +CO");
    }

    #[test]
    fn review_badge_trusts_the_github_decision_once_the_gate_opens() {
        let mut pr = make_pr();
        pr.reviewers = vec![ReviewerInfo {
            login: "carol".to_string(),
            state: ReviewerState::Approved,
            is_bot: false,
            is_team: false,
        }];
        pr.required_approving_review_count = 2;
        pr.requires_code_owner_reviews = true;
        pr.review_decision = Some("APPROVED".to_string());

        // The count says 1/2, GitHub says the PR can merge. GitHub wins.
        assert_eq!(review_badge(&pr), "✓ approved");
    }

    #[test]
    fn rows_start_the_review_badge_at_the_same_column() {
        let mut blocked = make_pr();
        blocked.title = "fix typo".to_string();
        blocked.author = "bo".to_string();
        blocked.assignees = Vec::new();
        blocked.reviewers = vec![ReviewerInfo {
            login: "bob".to_string(),
            state: ReviewerState::ChangesRequested,
            is_bot: false,
            is_team: false,
        }];

        let mut clean = make_pr();
        clean.author = "alexandra".to_string();
        clean.assignees = Vec::new();
        clean.reviewers = Vec::new();
        clean.required_approving_review_count = 0;
        clean.review_decision = None;

        let prs = vec![blocked, clean];
        let columns = pr_list_columns(&[0, 1], &prs, 200, true, false);
        let rows: Vec<Line<'static>> = prs
            .iter()
            .map(|pr| {
                build_pr_list_lines(
                    pr,
                    ListRowContext {
                        always_show_labels: &[],
                        selected: false,
                        marked: false,
                        is_muted: false,
                        show_repo: true,
                        local_mode: false,
                        author_color: crate::ui::theme::cyan(),
                        user_colors: None,
                        columns,
                    },
                )
                .remove(0)
            })
            .collect();

        assert_eq!(
            span_offset(&rows[0], "✗ changes 1"),
            span_offset(&rows[1], "—"),
        );
        // Everything after the badge stays aligned too.
        assert_eq!(span_offset(&rows[0], "+128"), span_offset(&rows[1], "+128"));
    }

    #[test]
    fn pr_list_columns_drop_elements_no_visible_row_has() {
        let mut pr = make_pr();
        pr.reviewers = Vec::new();
        pr.assignees = Vec::new();
        pr.required_approving_review_count = 0;
        pr.requires_code_owner_reviews = false;
        pr.unresolved_review_thread_count = 0;

        let columns = pr_list_columns(&[0], &[pr], 200, false, false);

        assert_eq!(columns.assignees, 0);
        assert_eq!(columns.comments, 0);
        // Review is the one tail element every row carries, so it never drops.
        assert!(columns.review > 0);
        assert!(columns.additions > 0);
        assert!(columns.deletions > 0);
    }

    #[test]
    fn pr_list_columns_caps_the_title_to_the_row_budget() {
        let mut pr = make_pr();
        pr.title = "x".repeat(200);
        let columns = pr_list_columns(&[0], &[pr], 200, false, false);

        assert!(!columns.compact);
        assert!(columns.title >= MIN_TITLE_WIDTH);
        assert!(columns.title < 200);
    }

    #[test]
    fn a_row_with_a_long_title_stays_within_the_list_width() {
        use unicode_width::UnicodeWidthStr;

        let mut pr = make_pr();
        pr.title = "refactor(scheduler): ".to_string() + &"long ".repeat(40);
        // Labels are appended past the budget on purpose; everything else fits.
        pr.labels = Vec::new();
        let width = 200;
        let columns = pr_list_columns(&[0], std::slice::from_ref(&pr), width, true, false);

        let mut line = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns,
            },
        )
        .remove(0);
        // draw() inserts the stack connector, which the prefix budget accounts for.
        line.spans.insert(2, Span::raw("  "));

        assert!(
            flatten_line(&line).width() <= width as usize,
            "row is {} wide but the list is {width}",
            flatten_line(&line).width()
        );
    }

    #[test]
    fn list_item_lines_restore_committed_metadata() {
        let pr = make_pr();

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: true,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        assert_eq!(lines.len(), 1);
        let top = flatten_line(&lines[0]);

        assert!(top.contains("● "));
        assert!(!top.contains("◆"));
        assert!(!top.contains("@ "));
        assert!(top.contains("example-org/example-app"));
        assert!(top.contains("#10420"));
        assert!(top.contains("add"), "unknown type keeps its literal prefix");
        assert!(top.contains("api,worker"));
        assert!(top.contains("update scheduler"));
        assert!(top.contains(&creation_age_stamp()));
        assert!(top.contains("@alice"));
        assert!(top.contains("+128 -42"));
        assert!(!top.contains("7 files"));
        assert!(!top.contains("✗ bob"));
        assert!(top.contains("@frontend"));
        assert!(top.contains("@backend"));
    }

    #[test]
    fn list_item_lines_close_the_row_with_the_label_column() {
        let mut pr = make_pr();
        pr.labels = vec![
            PrLabel {
                name: "backend".to_string(),
                color: Some((126, 156, 216)),
            },
            PrLabel {
                name: "frontend".to_string(),
                color: Some((149, 127, 184)),
            },
        ];

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );
        let row = flatten_line(&lines[0]);

        assert!(row.ends_with("[backend] [frontend]"), "row: {row:?}");
        assert!(row.find("comments 2").unwrap() < row.find("[backend]").unwrap());
        let backend = lines[0]
            .spans
            .iter()
            .find(|span| span.content.trim_start() == "[backend]")
            .expect("backend label should be rendered");
        assert_eq!(
            backend.style.fg,
            Some(crate::ui::label_color(crate::ui::theme::blue()))
        );
    }

    #[test]
    fn row_labels_drop_the_prefix_and_keep_the_github_hue() {
        let mut pr = make_pr();
        pr.labels = vec![
            PrLabel {
                name: "size/M".to_string(),
                color: Some((0x1d, 0x76, 0xdb)),
            },
            PrLabel {
                name: "area/api".to_string(),
                color: Some((0xd9, 0x3f, 0x0b)),
            },
            PrLabel {
                name: "area/db".to_string(),
                color: Some((0xd9, 0x3f, 0x0b)),
            },
        ];

        let spans = build_pr_label_spans(&pr);

        assert_eq!(label_texts(&spans), vec!["[M]", "[db]", "[api]"]);
        // Same GitHub color, same rendered color — the prefix no longer decides.
        assert_eq!(spans[1].style.fg, spans[2].style.fg);
        assert_ne!(spans[0].style.fg, spans[1].style.fg);
        assert_eq!(
            spans[0].style.fg,
            Some(crate::ui::label_color(Color::Rgb(0x1d, 0x76, 0xdb)))
        );
    }

    #[test]
    fn row_labels_without_a_prefix_keep_their_whole_name() {
        let mut pr = make_pr();
        pr.labels = vec![
            PrLabel {
                name: "bug".to_string(),
                color: Some((126, 156, 216)),
            },
            // A trailing separator leaves nothing to show, so the name stays whole.
            PrLabel {
                name: "size/".to_string(),
                color: Some((126, 156, 216)),
            },
        ];

        assert_eq!(
            label_texts(&build_pr_label_spans(&pr)),
            vec!["[bug]", "[size/]"]
        );
    }

    #[test]
    fn row_labels_past_the_column_cap_become_a_count() {
        let mut pr = make_pr();
        pr.labels = (0..6)
            .map(|i| PrLabel {
                name: format!("area/name{i}"),
                color: Some((126, 156, 216)),
            })
            .collect();

        // ` [name0]` is 8 columns, so three fill the cap exactly and the marker
        // has nowhere to go — two cells and ` +4` is the widest that fits.
        let spans = build_pr_label_spans(&pr);

        assert_eq!(label_texts(&spans), vec!["[name0]", "[name1]"]);
        assert_eq!(spans.last().map(|span| span.content.as_ref()), Some(" +4"));
        assert!(spans_width(&spans) <= LABELS_COLUMN_MAX);
    }

    #[test]
    fn row_labels_prioritize_shorter_names_when_the_column_is_full() {
        let mut pr = make_pr();
        pr.labels = vec![
            PrLabel {
                name: "area/very-long-label".to_string(),
                color: Some((126, 156, 216)),
            },
            PrLabel {
                name: "area/x".to_string(),
                color: Some((152, 187, 108)),
            },
            PrLabel {
                name: "area/api".to_string(),
                color: Some((228, 104, 118)),
            },
        ];

        let spans = build_pr_label_spans(&pr);

        assert_eq!(label_texts(&spans), vec!["[x]", "[api]"]);
        assert_eq!(spans.last().map(|span| span.content.as_ref()), Some(" +1"));
        assert_eq!(
            spans[0].style.fg,
            Some(crate::ui::label_color(crate::ui::theme::green()))
        );
        assert_eq!(
            spans[1].style.fg,
            Some(crate::ui::label_color(crate::ui::theme::red()))
        );
    }

    #[test]
    fn configured_labels_are_kept_before_shorter_labels() {
        let mut pr = make_pr();
        pr.labels = vec![
            PrLabel {
                name: "area/very-long-label".into(),
                color: None,
            },
            PrLabel {
                name: "area/x".into(),
                color: None,
            },
            PrLabel {
                name: "area/api".into(),
                color: None,
            },
        ];

        let spans = build_pr_label_spans_with_priority(&pr, &["area/very-long-label".into()]);
        assert_eq!(label_texts(&spans), vec!["[very-long-label]"]);
        assert_eq!(spans.last().map(|span| span.content.as_ref()), Some(" +2"));
    }

    #[test]
    fn configured_labels_can_exceed_the_column_cap() {
        let mut pr = make_pr();
        pr.labels = vec![
            PrLabel {
                name: "area/first-very-long-label".into(),
                color: None,
            },
            PrLabel {
                name: "area/second-very-long-label".into(),
                color: None,
            },
            PrLabel {
                name: "area/x".into(),
                color: None,
            },
        ];

        let spans = build_pr_label_spans_with_priority(
            &pr,
            &[
                "area/first-very-long-label".into(),
                "area/second-very-long-label".into(),
            ],
        );
        assert_eq!(
            label_texts(&spans),
            vec!["[first-very-long-label]", "[second-very-long-label]"]
        );
        assert_eq!(spans.last().map(|span| span.content.as_ref()), Some(" +1"));
    }

    #[test]
    fn list_row_uses_configured_label_priority() {
        let mut pr = make_pr();
        pr.labels = vec![
            PrLabel {
                name: "area/very-long-label".into(),
                color: None,
            },
            PrLabel {
                name: "area/x".into(),
                color: None,
            },
            PrLabel {
                name: "area/api".into(),
                color: None,
            },
        ];
        let configured = vec!["area/very-long-label".into()];
        let columns = pr_list_columns_with_priority(
            &[0],
            std::slice::from_ref(&pr),
            240,
            true,
            false,
            &configured,
        );
        let row = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &configured,
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns,
            },
        );

        assert!(flatten_line(&row[0]).ends_with("[very-long-label] +2"));
        assert_eq!(
            columns.labels,
            spans_width(&build_pr_label_spans_with_priority(&pr, &configured))
        );
    }

    #[test]
    fn row_labels_never_report_an_overflow_they_could_have_shown() {
        let mut pr = make_pr();
        // Three cells plus a marker exceed the cap; dropping one more has to
        // shrink the marker's own count, not leave a gap the cell would fit in.
        pr.labels = (0..4)
            .map(|i| PrLabel {
                name: format!("area/abcde{i}"),
                color: Some((126, 156, 216)),
            })
            .collect();

        let spans = build_pr_label_spans(&pr);
        let shown = label_texts(&spans).len();
        let marker = spans
            .last()
            .filter(|span| span.content.starts_with(" +"))
            .map(|span| span.content.to_string());

        assert_eq!(marker, Some(format!(" +{}", pr.labels.len() - shown)));
        assert!(spans_width(&spans) <= LABELS_COLUMN_MAX);
    }

    #[test]
    fn list_item_lines_show_unresolved_review_comments_for_my_pr() {
        let pr = make_pr();

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        assert!(flatten_line(&lines[0]).contains("● comments 2"));

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let nerd_lines = build_pr_list_lines(
                &pr,
                ListRowContext {
                    always_show_labels: &[],
                    selected: false,
                    marked: false,
                    is_muted: false,
                    show_repo: false,
                    local_mode: false,
                    author_color: crate::ui::theme::cyan(),
                    user_colors: None,
                    columns: PrListColumns::default(),
                },
            );
            assert!(flatten_line(&nerd_lines[0]).contains("\u{ec0a}  comments 2"));
        });
    }

    #[test]
    fn list_item_lines_keep_attention_labels_out_of_the_row() {
        let mut pr = make_pr();
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 2;
        let row = flatten_line(
            &build_pr_list_lines(
                &pr,
                ListRowContext {
                    always_show_labels: &[],
                    selected: false,
                    marked: false,
                    is_muted: false,
                    show_repo: false,
                    local_mode: false,
                    author_color: crate::ui::theme::white(),
                    user_colors: None,
                    columns: PrListColumns::default(),
                },
            )[0],
        );

        assert!(!row.contains("respond"));
    }

    #[test]
    fn list_item_lines_put_unresolved_review_comments_at_the_right_end() {
        let pr = make_pr();
        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );
        let row = flatten_line(&lines[0]);

        assert!(row.find("comments 2").unwrap() > row.find("+128 -42").unwrap());
    }

    #[test]
    fn list_item_lines_render_title_without_quotes() {
        let pr = make_pr();
        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let title_span = lines[0]
            .spans
            .iter()
            .find(|span| span.content.contains("update scheduler"))
            .expect("title span should exist");

        assert_eq!(title_span.content.as_ref(), "update scheduler");
        assert!(!title_span.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn build_pr_list_lines_renders_other_draft_in_owner_column() {
        let mut pr = make_pr();
        pr.draft = true;
        pr.review_state = ReviewState::Other;
        pr.is_author = false;
        pr.directly_requested = false;
        pr.review_decision = None;
        pr.checks_state = ChecksState::Pending;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let spans: Vec<_> = lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(spans[2], "○ ");
        assert_eq!(spans[3], " ");
        assert_eq!(spans[4], "◌ ");
        assert!(flatten_line(&lines[0]).contains("example-org/example-app"));
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn build_pr_list_lines_colors_pr_number_cyan_for_my_pr_and_dims_others() {
        let mut mine = make_pr();
        mine.number = 42;
        mine.is_author = true;

        let mut other = make_pr();
        other.number = 42;
        other.is_author = false;

        let ctx = |selected, is_muted| ListRowContext {
            always_show_labels: &[],
            selected,
            marked: false,
            is_muted,
            show_repo: false,
            local_mode: false,
            author_color: crate::ui::theme::cyan(),
            user_colors: None,
            columns: PrListColumns::default(),
        };

        let mine_lines = build_pr_list_lines(&mine, ctx(false, false));
        let mine_num_idx = mine_lines[0]
            .spans
            .iter()
            .position(|span| span.content.as_ref() == "#42")
            .expect("my PR number span");
        let mine_num = &mine_lines[0].spans[mine_num_idx];
        let mine_pad = &mine_lines[0].spans[mine_num_idx + 1];

        assert_eq!(mine_num.style.fg, Some(crate::ui::theme::cyan()));
        assert_eq!(mine_num.style.bg, None);
        assert!(!mine_num.style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(mine_pad.content.as_ref(), "    ");

        let other_lines = build_pr_list_lines(&other, ctx(false, false));
        let other_num = other_lines[0]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "#42")
            .expect("other PR number span");
        assert_eq!(other_num.style.fg, Some(crate::ui::theme::dark_gray()));
        assert_eq!(other_num.style.bg, None);
        assert_eq!(
            span_offset(&mine_lines[0], "#42"),
            span_offset(&other_lines[0], "#42")
        );

        let muted_mine_lines = build_pr_list_lines(&mine, ctx(false, true));
        let muted_num = muted_mine_lines[0]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "#42")
            .expect("muted PR number span");
        assert_eq!(muted_num.style.fg, Some(crate::ui::theme::dark_gray()));
        assert_eq!(muted_num.style.bg, None);
    }

    #[test]
    fn build_pr_list_lines_renders_mine_draft_in_owner_column_after_ci() {
        let mut pr = make_pr();
        pr.draft = true;
        pr.review_state = ReviewState::Mine;
        pr.directly_requested = false;
        pr.checks_state = ChecksState::Success;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let spans: Vec<_> = lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(spans[2], "✓ ");
        assert_eq!(spans[3], " ");
        let owner_span = &lines[0].spans[4];

        assert_eq!(owner_span.content.as_ref(), "◌ ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::dark_gray()));

        let subject = title_subject(&pr.title);
        let title_span = lines[0]
            .spans
            .iter()
            .find(|span| span.content.contains(subject))
            .expect("draft title span");
        assert_eq!(title_span.style.fg, Some(crate::ui::theme::dark_gray()));

        let selected_style = title_style(true);
        assert_eq!(selected_style.fg, Some(crate::ui::theme::white()));
        assert!(selected_style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn build_pr_list_lines_hides_local_worktree_state() {
        let mut pr = make_pr();
        pr.draft = false;
        pr.directly_requested = false;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let owner_span = &lines[0].spans[4];

        assert_eq!(owner_span.content.as_ref(), "● ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::yellow()));
    }

    #[test]
    fn build_pr_list_lines_emphasizes_direct_request_on_owner_column() {
        let mut pr = make_pr();
        pr.directly_requested = true;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let row = flatten_line(&lines[0]);
        let owner_span = &lines[0].spans[4];

        assert!(!row.contains("@ "));
        assert_eq!(owner_span.content.as_ref(), "● ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::yellow()));
        assert!(owner_span.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn build_pr_list_lines_colors_owner_column_for_ready_to_merge() {
        let mut pr = make_pr();
        pr.checks_state = ChecksState::Success;
        pr.review_decision = None;
        pr.merge_state_status = Some("CLEAN".to_string());

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let owner_span = &lines[0].spans[4];

        assert_eq!(owner_span.content.as_ref(), "● ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::green()));
    }

    #[test]
    fn build_pr_list_lines_keeps_clean_stacked_pr_owner_column_non_green() {
        let mut pr = make_pr();
        pr.checks_state = ChecksState::Success;
        pr.review_decision = None;
        pr.merge_state_status = Some("CLEAN".to_string());
        pr.stacked_base_ref_name = "parent-branch".to_string();

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let owner_span = &lines[0].spans[4];

        assert_eq!(owner_span.content.as_ref(), "● ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::yellow()));
    }

    #[test]
    fn build_pr_list_lines_colors_clean_pr_without_check_rollup_green() {
        let mut pr = make_pr();
        pr.checks_state = ChecksState::Unknown;
        pr.review_decision = None;
        pr.merge_state_status = Some("CLEAN".to_string());

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let owner_span = &lines[0].spans[4];

        assert_eq!(owner_span.content.as_ref(), "● ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::green()));
    }

    #[test]
    fn build_pr_list_lines_colors_other_owner_column_for_ready_to_merge() {
        let mut pr = make_pr();
        pr.review_state = ReviewState::Other;
        pr.is_author = false;
        pr.checks_state = ChecksState::Success;
        pr.review_decision = None;
        pr.merge_state_status = Some("CLEAN".to_string());

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let owner_span = &lines[0].spans[4];

        assert_eq!(owner_span.content.as_ref(), "● ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::green()));
    }

    #[test]
    fn build_pr_list_lines_keeps_unknown_merge_state_yellow() {
        let mut pr = make_pr();
        pr.checks_state = ChecksState::Success;
        pr.review_decision = None;
        pr.merge_state_status = Some("UNKNOWN".to_string());

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let owner_span = &lines[0].spans[4];

        assert_eq!(owner_span.content.as_ref(), "● ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::yellow()));
    }

    #[test]
    fn build_pr_list_lines_colors_owner_column_for_auto_merge() {
        let mut pr = make_pr();
        pr.auto_merge_enabled = true;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let owner_span = &lines[0].spans[4];

        assert_eq!(owner_span.content.as_ref(), "◉ ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::magenta()));
    }

    #[test]
    fn build_pr_list_lines_use_filled_shape_for_open_other_pr() {
        let mut pr = make_pr();
        pr.draft = false;
        pr.review_state = ReviewState::Other;
        pr.directly_requested = false;
        pr.review_decision = None;
        pr.checks_state = ChecksState::Pending;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let top = flatten_line(&lines[0]);
        assert!(top.contains("● "));
        assert!(top.contains("example-org/example-app"));
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn list_item_lines_show_unknown_ci_apart_from_pending() {
        let mut pr = make_pr();
        pr.checks_state = ChecksState::Unknown;
        pr.review_decision = None;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let checks_span = &lines[0].spans[2];
        let owner_span = &lines[0].spans[4];

        assert_eq!(checks_span.content.as_ref(), "· ");
        assert_eq!(checks_span.style.fg, Some(crate::ui::theme::dark_gray()));
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::yellow()));
    }

    #[test]
    fn list_item_lines_show_pending_only_ci_apart_from_running() {
        let mut pr = make_pr();
        pr.directly_requested = false;
        pr.status_hydrated = true;
        pr.checks_state = ChecksState::Pending;
        pr.review_decision = Some("APPROVED".to_string());
        pr.check_runs = vec![
            crate::types::CheckRun {
                name: "test".to_string(),
                state: ChecksState::Success,
                status: "COMPLETED".to_string(),
                details_url: String::new(),
                conclusion: "SUCCESS".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
            crate::types::CheckRun {
                name: "deploy-approval".to_string(),
                state: ChecksState::Pending,
                status: "WAITING".to_string(),
                details_url: String::new(),
                conclusion: String::new(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
        ];

        let render = |pr: &PullRequest| {
            build_pr_list_lines(
                pr,
                ListRowContext {
                    always_show_labels: &[],
                    selected: false,
                    marked: false,
                    is_muted: false,
                    show_repo: true,
                    local_mode: false,
                    author_color: crate::ui::theme::cyan(),
                    user_colors: None,
                    columns: PrListColumns::default(),
                },
            )
        };

        let pending_only = render(&pr);
        let checks_span = &pending_only[0].spans[2];
        assert_eq!(checks_span.content.as_ref(), "‖ ");
        assert_eq!(checks_span.style.fg, Some(crate::ui::theme::blue()));
        assert_eq!(
            pr_detail_status_label(&pr),
            Some(("CI pending".to_string(), crate::ui::theme::blue()))
        );

        pr.check_runs.push(crate::types::CheckRun {
            name: "build".to_string(),
            state: ChecksState::Pending,
            status: "IN_PROGRESS".to_string(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: Some("2026-07-21T10:00:00Z".to_string()),
            completed_at: None,
            output_summary: String::new(),
        });
        let running = render(&pr);
        let checks_span = &running[0].spans[2];
        assert_eq!(checks_span.content.as_ref(), "○ ");
        assert_eq!(checks_span.style.fg, Some(crate::ui::theme::yellow()));
        assert_eq!(
            pr_detail_status_label(&pr),
            Some(("CI running".to_string(), crate::ui::theme::yellow()))
        );
    }

    #[test]
    fn list_rows_summarize_review_state_as_counts() {
        let mut pr = make_pr();
        pr.reviewers = vec![
            ReviewerInfo {
                login: "alice".to_string(),
                state: ReviewerState::Approved,
                is_bot: false,
                is_team: false,
            },
            ReviewerInfo {
                login: "release-bot".to_string(),
                state: ReviewerState::Approved,
                is_bot: true,
                is_team: false,
            },
            ReviewerInfo {
                login: "bob".to_string(),
                state: ReviewerState::Pending,
                is_bot: false,
                is_team: false,
            },
        ];
        pr.reviewers.push(ReviewerInfo {
            login: "carol".to_string(),
            state: ReviewerState::ChangesRequested,
            is_bot: false,
            is_team: false,
        });
        pr.required_approving_review_count = 2;
        pr.requires_code_owner_reviews = true;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );
        let row = flatten_line(&lines[0]);

        // Reviewer names make rows grow without bound; counts do not.
        assert_eq!(row.matches("alice").count(), 1, "only the author's @alice");
        assert!(!row.contains("release-bot"));
        assert!(!row.contains("bob"));
        assert!(!row.contains("carol"));
        assert!(row.contains("✗ changes 1"));
        assert!(row.contains("+CO"));
    }

    #[test]
    fn list_rows_show_the_review_gate_without_inventing_a_count() {
        let mut pr = make_pr();
        pr.review_decision = Some("REVIEW_REQUIRED".to_string());
        pr.required_approving_review_count = 0;
        pr.reviewers = Vec::new();

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let row = flatten_line(&lines[0]);
        assert!(row.contains("○ required"));
        // Branch protection reported no numeric minimum, so no ratio is shown.
        assert!(!row.contains("0/0"));
    }

    #[test]
    fn list_item_lines_show_elapsed_time_since_creation() {
        let mut pr = make_pr();
        let now = time::OffsetDateTime::now_utc();
        pr.created_at = (now - time::Duration::days(2))
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        pr.updated_at = now
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let row = flatten_line(&lines[0]);

        assert!(row.contains("2d ago"), "{row}");
    }

    #[test]
    fn list_item_lines_leave_conflict_status_column_clear_for_stacked_pr() {
        let mut pr = make_pr();
        pr.base_ref_name = "parent-branch".to_string();
        pr.head_ref_name = "child-branch".to_string();
        pr.stacked_base_ref_name = "parent-branch".to_string();

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let row = flatten_line(&lines[0]);
        let spans: Vec<_> = lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(spans[2], "✗ ");
        assert_eq!(spans[3], " ");
        assert_eq!(spans[4], "● ");
        assert!(!row.contains("⇡ parent-branch"));
        assert!(!row.contains("child-branch"));
    }

    #[test]
    fn stack_connectors_mark_parent_middle_and_leaf_rows() {
        let mut parent = make_pr();
        parent.head_ref_name = "stack/parent".to_string();
        let mut child = make_pr();
        child.head_ref_name = "stack/child".to_string();
        child.base_ref_name = "stack/parent".to_string();
        let mut grandchild = make_pr();
        grandchild.head_ref_name = "stack/grandchild".to_string();
        grandchild.base_ref_name = "stack/child".to_string();
        let unrelated = make_pr();
        let prs = vec![parent, child, grandchild, unrelated];
        let visible = vec![0, 1, 2, 3];

        let connectors = stack_connectors(&visible, &prs);
        assert_eq!(connectors[&0], "┌ ");
        assert_eq!(connectors[&1], "├ ");
        assert_eq!(connectors[&2], "└ ");
        assert_eq!(connectors[&3], "  ");
        assert!(
            connectors
                .values()
                .all(|connector| unicode_width::UnicodeWidthStr::width(*connector) == 2)
        );
    }

    #[test]
    fn stack_connectors_mark_non_last_sibling_as_a_branch() {
        let mut parent = make_pr();
        parent.head_ref_name = "stack/parent".to_string();
        let mut first_child = make_pr();
        first_child.base_ref_name = "stack/parent".to_string();
        let mut last_child = make_pr();
        last_child.base_ref_name = "stack/parent".to_string();
        let prs = vec![parent, first_child, last_child];

        let connectors = stack_connectors(&[0, 1, 2], &prs);

        assert_eq!(connectors[&0], "┌ ");
        assert_eq!(connectors[&1], "├ ");
        assert_eq!(connectors[&2], "└ ");
    }

    #[test]
    fn stack_connector_keeps_stacked_marker_when_parent_is_not_visible() {
        let mut child = make_pr();
        child.base_ref_name = "stack/parent".to_string();
        child.stacked_base_ref_name = "stack/parent".to_string();
        let prs = vec![child];

        assert_eq!(stack_connectors(&[0], &prs)[&0], "┆ ");
    }

    #[test]
    fn stack_connectors_mark_official_stack_pairs_by_position() {
        let mut parent = make_pr();
        parent.stack_number = Some(1);
        parent.stack_position = Some(1);
        let mut child = make_pr();
        child.stack_number = Some(1);
        child.stack_position = Some(2);
        let prs = vec![parent, child];

        let connectors = stack_connectors(&[0, 1], &prs);

        assert_eq!(connectors[&0], "┌ ");
        assert_eq!(connectors[&1], "└ ");
    }

    #[test]
    fn stack_connector_keeps_stacked_marker_when_official_parent_is_not_visible() {
        let mut child = make_pr();
        child.stack_number = Some(1);
        child.stack_position = Some(2);
        let prs = vec![child];

        assert_eq!(stack_connectors(&[0], &prs)[&0], "┆ ");
    }

    #[test]
    fn list_item_lines_prefer_conflict_over_stacked_status() {
        let mut pr = make_pr();
        pr.conflicting = true;
        pr.base_ref_name = "parent-branch".to_string();
        pr.head_ref_name = "child-branch".to_string();
        pr.stacked_base_ref_name = "parent-branch".to_string();

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let spans: Vec<_> = lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(spans[2], "⚠ ");
        assert_eq!(spans[3], " ");
        assert_eq!(spans[4], "● ");
    }

    #[test]
    fn list_rows_show_branches_and_non_author_assignees_but_omit_reviewers() {
        let mut pr = make_pr();
        pr.base_ref_name = "main".to_string();
        pr.head_ref_name = "feature/branch-label".to_string();
        let columns = pr_list_columns(&[0], std::slice::from_ref(&pr), 240, true, false);

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns,
            },
        );

        let row = flatten_line(&lines[0]);

        assert!(row.contains("feature/branch-label"));
        assert!(!row.contains("✗ bob"));
        assert!(row.contains("@frontend"));
        assert!(row.contains("@backend"));
        assert_eq!(row.matches("@alice").count(), 1);
    }

    #[test]
    fn list_rows_use_the_author_color_for_the_same_user_as_an_assignee() {
        let mut assigned_pr = make_pr();
        assigned_pr.assignees = vec!["bob".to_string()];
        let mut authored_pr = make_pr();
        authored_pr.author = "bob".to_string();
        authored_pr.assignees.clear();
        let user_colors = HashMap::from([
            ("alice".to_string(), crate::ui::theme::cyan()),
            ("bob".to_string(), crate::ui::theme::magenta()),
        ]);

        let render = |pr: &PullRequest, author_color| {
            build_pr_list_lines(
                pr,
                ListRowContext {
                    always_show_labels: &[],
                    selected: false,
                    marked: false,
                    is_muted: false,
                    show_repo: true,
                    local_mode: false,
                    author_color,
                    user_colors: Some(&user_colors),
                    columns: PrListColumns::default(),
                },
            )
        };
        let assigned = render(&assigned_pr, crate::ui::theme::cyan());
        let authored = render(&authored_pr, crate::ui::theme::magenta());
        let bob_color = |lines: &[Line<'_>]| {
            lines[0]
                .spans
                .iter()
                .find(|span| span.content.contains("@bob"))
                .and_then(|span| span.style.fg)
        };

        assert_eq!(bob_color(&assigned), Some(crate::ui::theme::magenta()));
        assert_eq!(bob_color(&assigned), bob_color(&authored));
    }

    #[test]
    fn list_rows_cap_long_branch_names() {
        let mut pr = make_pr();
        pr.head_ref_name = "feature/".to_string() + &"very-long-branch-name-".repeat(4);
        let columns = pr_list_columns(&[0], std::slice::from_ref(&pr), 240, true, false);

        assert_eq!(columns.branch, BRANCH_COLUMN_MAX);

        let row = flatten_line(
            &build_pr_list_lines(
                &pr,
                ListRowContext {
                    always_show_labels: &[],
                    selected: false,
                    marked: false,
                    is_muted: false,
                    show_repo: true,
                    local_mode: false,
                    author_color: crate::ui::theme::cyan(),
                    user_colors: None,
                    columns,
                },
            )[0],
        );
        assert!(row.contains('…'));
        assert!(!row.contains(&pr.head_ref_name));
    }

    #[test]
    fn list_rows_hide_repo_when_common_repo_is_shared() {
        let pr = make_pr();
        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );
        let row = flatten_line(&lines[0]);

        assert!(!row.contains("example-org/example-app"));
        assert!(row.contains("#10420"));
    }

    #[test]
    fn build_pr_list_lines_renders_muted_icon_in_owner_column() {
        let mut pr = make_pr();
        pr.draft = false;
        pr.review_state = ReviewState::Other;
        pr.directly_requested = false;

        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: true,
                show_repo: true,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );

        let owner_span = lines[0]
            .spans
            .iter()
            .find(|span| span.content == "⊘ " || span.content == "● ")
            .expect("owner marker span should exist");

        assert_eq!(owner_span.content.as_ref(), "⊘ ");
        assert_eq!(owner_span.style.fg, Some(crate::ui::theme::dark_gray()));
    }

    fn compact_pr(number: u64, title: &str) -> PullRequest {
        let mut pr = make_pr();
        pr.number = number;
        pr.title = title.to_string();
        pr.checks_state = ChecksState::Success;
        pr.is_author = false;
        pr.draft = false;
        pr.conflicting = false;
        pr.directly_requested = false;
        pr
    }

    fn my_pr(title: &str) -> PullRequest {
        let mut pr = compact_pr(10201, title);
        pr.is_author = true;
        pr.reviewers = Vec::new();
        pr.review_decision = None;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 0;
        pr.merge_state_status = Some("BLOCKED".to_string());
        pr
    }

    fn compact_row(
        pr: &PullRequest,
        title_width: usize,
        selected: bool,
        marked: bool,
        connector: &'static str,
    ) -> Line<'static> {
        build_pr_list_lines_with_badges(
            pr,
            ListRowContext {
                always_show_labels: &[],
                selected,
                marked,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns {
                    title: title_width,
                    compact: true,
                    ..PrListColumns::default()
                },
            },
            &[],
            0,
            Span::raw(""),
            connector,
        )
        .remove(0)
    }

    fn action_cell(pr: &PullRequest) -> Span<'static> {
        compact_row(pr, 10, false, false, "  ").spans[1].clone()
    }

    #[test]
    fn compact_row_drops_the_number_and_the_type_glyph() {
        let pr = compact_pr(10201, "fix(http-client): タイムアウトを設定する");

        let text = flatten_line(&compact_row(&pr, 40, true, false, "  "));

        assert!(
            text.starts_with("▶  http-client タイムアウトを設定する"),
            "{text}"
        );
        assert!(!text.contains("10201"), "{text}");
    }

    #[test]
    fn compact_row_keeps_the_scope_tint() {
        let pr = compact_pr(10201, "fix(http-client): subject");

        let line = compact_row(&pr, 40, false, false, "  ");

        let scope = line
            .spans
            .iter()
            .find(|span| span.content.starts_with("http-client"))
            .map(|span| span.style);
        assert_eq!(scope, Some(Style::default().fg(scope_color())));
    }

    #[test]
    fn compact_row_shows_only_the_subject_when_the_title_has_no_scope() {
        let pr = compact_pr(10301, "chore: enable lint rule");

        let text = flatten_line(&compact_row(&pr, 40, false, false, "  "));

        assert!(text.starts_with("   enable lint rule"), "{text}");
    }

    #[test]
    fn compact_row_marks_a_review_requested_from_me_while_checks_run() {
        let mut pr = compact_pr(1, "fix: x");
        pr.directly_requested = true;
        pr.checks_state = ChecksState::Pending;

        let cell = action_cell(&pr);

        assert_eq!(cell.content.as_ref(), "@");
        assert_eq!(cell.style.fg, Some(crate::ui::theme::yellow()));
    }

    #[test]
    fn compact_row_marks_a_review_requested_from_me_that_is_ready_to_unblock() {
        let mut pr = compact_pr(1, "fix: x");
        pr.directly_requested = true;
        pr.review_state = ReviewState::Requested;
        pr.review_decision = None;

        let cell = action_cell(&pr);

        assert_eq!(cell.content.as_ref(), ">");
        assert_eq!(cell.style.fg, Some(crate::ui::theme::green()));
        assert!(cell.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn compact_row_marks_a_review_requested_from_me_that_is_blocked() {
        let mut pr = compact_pr(1, "fix: x");
        pr.directly_requested = true;
        pr.review_state = ReviewState::Requested;
        pr.checks_state = ChecksState::Failure;

        let cell = action_cell(&pr);

        assert_eq!(cell.content.as_ref(), "×");
        assert_eq!(cell.style.fg, Some(crate::ui::theme::dark_gray()));
    }

    #[test]
    fn compact_row_keeps_the_author_mark_over_the_reviewer_turn() {
        let mut pr = my_pr("fix: x");
        pr.directly_requested = true;
        pr.review_decision = Some("CHANGES_REQUESTED".to_string());

        assert_eq!(action_cell(&pr).content.as_ref(), "!");
    }

    #[test]
    fn compact_row_skips_a_review_request_on_a_draft() {
        let mut pr = compact_pr(1, "fix: x");
        pr.directly_requested = true;
        pr.draft = true;

        assert_eq!(action_cell(&pr).content.as_ref(), " ");
    }

    #[test]
    fn compact_row_marks_my_pr_that_needs_a_reply_over_one_that_needs_a_fix() {
        let mut pr = my_pr("fix: x");
        pr.review_decision = Some("CHANGES_REQUESTED".to_string());
        pr.checks_state = ChecksState::Failure;

        let cell = action_cell(&pr);

        assert_eq!(cell.content.as_ref(), "!");
        assert_eq!(cell.style.fg, Some(crate::ui::theme::red()));
    }

    #[test]
    fn compact_row_marks_my_pr_that_needs_a_fix() {
        let mut pr = my_pr("fix: x");
        pr.conflicting = true;

        let cell = action_cell(&pr);

        assert_eq!(cell.content.as_ref(), "✗");
        assert_eq!(cell.style.fg, Some(crate::ui::theme::red()));
    }

    #[test]
    fn compact_row_marks_my_pr_that_is_ready_to_merge() {
        let mut pr = my_pr("fix: x");
        pr.merge_state_status = Some("CLEAN".to_string());

        let cell = action_cell(&pr);

        assert_eq!(cell.content.as_ref(), "✓");
        assert_eq!(cell.style.fg, Some(crate::ui::theme::green()));
    }

    #[test]
    fn compact_row_leaves_the_action_cell_blank_when_nothing_is_on_me() {
        let waiting = my_pr("fix: x");
        let mut muted_request = compact_pr(1, "fix: x");
        muted_request.directly_requested = true;

        assert_eq!(action_cell(&waiting).content.as_ref(), " ");
        assert_eq!(action_cell(&compact_pr(1, "fix: x")).content.as_ref(), " ");
        let muted = build_pr_list_lines_with_badges(
            &muted_request,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: true,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::cyan(),
                user_colors: None,
                columns: PrListColumns {
                    title: 10,
                    compact: true,
                    ..PrListColumns::default()
                },
            },
            &[],
            0,
            Span::raw(""),
            "  ",
        )
        .remove(0);
        assert_eq!(muted.spans[1].content.as_ref(), " ");
    }

    #[test]
    fn compact_title_survives_emoji_wider_than_their_chars() {
        let spans = compact_title_spans("❤\u{fe0f}❤\u{fe0f}❤\u{fe0f}", 4, false, false);
        assert!(!spans.is_empty());
    }

    #[test]
    fn compact_row_renders_a_plain_title_whole() {
        let pr = compact_pr(10302, "環境変数の戻し忘れを直す");

        let text = flatten_line(&compact_row(&pr, 40, false, false, "  "));

        assert!(text.starts_with("   環境変数の戻し忘れを直す"), "{text}");
    }

    #[test]
    fn compact_row_cuts_a_long_title_with_an_ellipsis_inside_its_budget() {
        let pr = compact_pr(
            10201,
            "fix(http-client): タイムアウトを設定するための非常に長い説明文がここに入る",
        );

        let line = compact_row(&pr, 24, false, false, "  ");
        let text = flatten_line(&line);

        let prefix = COMPACT_MARKER_WIDTH;
        assert!(text.contains("…"), "{text}");
        assert!(!text.contains("説明文"), "{text}");
        assert!(span_offset(&line, "…") < prefix + 24, "{text}");
        assert!(span_offset(&line, "alice") >= prefix + 24, "{text}");
    }

    #[test]
    fn compact_rows_start_the_suffix_at_the_same_column() {
        let short = compact_pr(10201, "fix(app): short");
        let mut long = compact_pr(
            10202,
            "fix(app): a subject much longer than the budget allows",
        );
        long.directly_requested = true;

        let short_line = compact_row(&short, 30, false, false, "  ");
        let long_line = compact_row(&long, 30, false, false, "  ");

        assert_eq!(
            span_offset(&short_line, "alice"),
            span_offset(&long_line, "alice")
        );
    }

    #[test]
    fn compact_row_keeps_marked_selected_and_stack_state_visible() {
        let mut pr = compact_pr(10201, "fix: x");
        pr.directly_requested = true;

        let marked = flatten_line(&compact_row(&pr, 10, true, true, "  "));
        let selected = flatten_line(&compact_row(&pr, 10, true, false, "  "));
        let stacked = flatten_line(&compact_row(&pr, 10, false, false, "└ "));
        let stacked_selected = flatten_line(&compact_row(&pr, 10, true, false, "┌ "));
        let stacked_partial = flatten_line(&compact_row(&pr, 10, false, false, "┆ "));
        let plain = flatten_line(&compact_row(&pr, 10, false, false, "  "));

        assert!(marked.starts_with("▎@ x"), "{marked}");
        assert!(selected.starts_with("▶@ x"), "{selected}");
        assert!(stacked.starts_with("└@ x"), "{stacked}");
        assert!(stacked_selected.starts_with("┌@ x"), "{stacked_selected}");
        assert!(stacked_partial.starts_with("┆@ x"), "{stacked_partial}");
        assert!(plain.starts_with(" @ x"), "{plain}");
    }

    fn crowded_pr() -> PullRequest {
        let mut pr = compact_pr(
            10421,
            "chore(deps): bump go.opentelemetry.io/otel/trace from 1.45.0 to 1.47.0",
        );
        pr.author = "dependabot[bot]".to_string();
        pr.head_ref_name =
            "dependabot/go_modules/go.opentelemetry.io/otel/trace-1.47.0".to_string();
        pr.assignees = vec!["alice".to_string(), "bob".to_string()];
        pr.additions = 1280;
        pr.deletions = 420;
        pr.comment_count = 12;
        pr.labels = vec![
            PrLabel {
                name: "dependencies".to_string(),
                color: Some((126, 156, 216)),
            },
            PrLabel {
                name: "go".to_string(),
                color: Some((149, 127, 184)),
            },
        ];
        pr
    }

    #[test]
    fn half_screen_rows_drop_trailing_columns_before_going_compact() {
        let columns = pr_list_columns(&[0], &[crowded_pr()], 130, false, false);

        assert!(!columns.compact, "{columns:?}");
        assert!(columns.title >= MIN_TITLE_WIDTH, "{columns:?}");
        assert!(!columns.shows(TailColumn::Labels), "{columns:?}");
        assert!(!columns.shows(TailColumn::Branch), "{columns:?}");
        assert!(columns.shows(TailColumn::Additions), "{columns:?}");
    }

    #[test]
    fn dropped_columns_are_not_rendered() {
        let pr = crowded_pr();
        let columns = pr_list_columns(&[0], std::slice::from_ref(&pr), 130, false, false);

        let text = flatten_line(
            &build_pr_list_lines(
                &pr,
                ListRowContext {
                    always_show_labels: &[],
                    selected: false,
                    marked: false,
                    is_muted: false,
                    show_repo: false,
                    local_mode: false,
                    author_color: crate::ui::theme::cyan(),
                    user_colors: None,
                    columns,
                },
            )[0],
        );

        assert!(!text.contains("dependabot/go_modules"), "{text}");
        assert!(!text.contains("dependencies"), "{text}");
        assert!(text.contains("@dependabot[bot]"), "{text}");
    }

    #[test]
    fn phone_rows_still_go_compact() {
        let columns = pr_list_columns(&[0], &[crowded_pr()], 55, false, false);

        assert!(columns.compact, "{columns:?}");
    }

    #[test]
    fn compact_columns_budget_the_title_from_the_row_width() {
        let mut pr = compact_pr(10201, &"x".repeat(200));
        pr.title = format!("fix(app): {}", "x".repeat(200));

        let columns = pr_list_columns(&[0], &[pr], 55, false, false);

        assert!(columns.compact);
        assert_eq!(columns.title, 55 - COMPACT_MARKER_WIDTH);
    }

    #[test]
    fn pr_list_columns_cache_reuses_badges_until_inputs_change() {
        PR_LIST_COLUMNS_CACHE.with(|cell| *cell.borrow_mut() = None);

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_pull_requests_for_test(vec![crowded_pr()]);
        let visible = app.visible_prs();

        let (first_badges, first_width, first_cols) =
            cached_pr_list_columns(&visible, &app, 140, false, 0);
        let (second_badges, second_width, second_cols) =
            cached_pr_list_columns(&visible, &app, 140, false, 0);
        assert!(std::rc::Rc::ptr_eq(&first_badges, &second_badges));
        assert_eq!(first_width, second_width);
        assert_eq!(first_cols, second_cols);

        // Changing width invalidates the cached layout.
        let (narrow_badges, _, narrow_cols) = cached_pr_list_columns(&visible, &app, 60, false, 0);
        assert!(!std::rc::Rc::ptr_eq(&second_badges, &narrow_badges));
        assert!(narrow_cols.compact);
        PR_LIST_COLUMNS_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn pr_list_visible_bounds_matches_ratatui_list_with_group_headers() {
        use crate::app::pr_sections::PrListRow;
        use ratatui::{Terminal, backend::TestBackend};

        let rows = vec![
            PrListRow::Group {
                name: "First".into(),
                count: 2,
                collapsed: false,
            },
            PrListRow::Pr(0),
            PrListRow::Pr(1),
            PrListRow::Group {
                name: "Second".into(),
                count: 3,
                collapsed: false,
            },
            PrListRow::Pr(2),
            PrListRow::Pr(3),
            PrListRow::Pr(4),
            PrListRow::Group {
                name: "Third".into(),
                count: 2,
                collapsed: false,
            },
            PrListRow::Pr(5),
            PrListRow::Pr(6),
        ];
        let items: Vec<ListItem> = rows
            .iter()
            .enumerate()
            .map(|(pos, row)| match row {
                PrListRow::Pr(idx) => ListItem::new(Line::from(format!("pr-{idx}"))),
                PrListRow::Group { name, .. } if pos == 0 => {
                    ListItem::new(Line::from(name.clone()))
                }
                PrListRow::Group { name, .. } => {
                    ListItem::new(vec![Line::default(), Line::from(name.clone())])
                }
            })
            .collect();

        for viewport_height in [3u16, 5, 8] {
            let mut ratatui_state = ratatui::widgets::ListState::default();
            let mut our_offset = 0usize;
            let mut terminal =
                Terminal::new(TestBackend::new(40, viewport_height)).expect("test terminal");
            let sequence = [
                0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 9, 0,
            ];
            for selected in sequence {
                ratatui_state.select(Some(selected));
                terminal
                    .draw(|frame| {
                        let area = frame.area();
                        frame.render_stateful_widget(
                            List::new(items.clone()),
                            area,
                            &mut ratatui_state,
                        );
                    })
                    .unwrap();
                let (first, last) = pr_list_visible_bounds(
                    &rows,
                    Some(selected),
                    our_offset,
                    viewport_height as usize,
                );
                our_offset = first;
                assert_eq!(
                    our_offset,
                    ratatui_state.offset(),
                    "height={viewport_height} selected={selected}"
                );
                assert!(selected >= first && selected < last);
            }
        }
    }

    #[test]
    fn pr_list_max_row_width_matches_rendered_rows_in_wide_and_compact_modes() {
        use crate::app::pr_sections::PrListRow;

        let mut pr1 = crowded_pr();
        pr1.owner = "org-one".into();
        pr1.repo = "repo-alpha".into();
        let mut pr2 = compact_pr(42, "feat(ui): smooth scrolling across long lists");
        pr2.owner = "org-two".into();
        pr2.repo = "repo-beta".into();
        pr2.state = crate::types::PrState::Merged;
        let prs = vec![pr1, pr2];
        let visible = vec![0, 1];
        let list_rows = vec![
            PrListRow::Group {
                name: "Review".into(),
                count: 2,
                collapsed: false,
            },
            PrListRow::Pr(0),
            PrListRow::Pr(1),
        ];

        for (items_width, show_repo, agent_column_width) in [
            (180u16, false, 0usize),
            (140, true, 3),
            (55, false, 0),
            (55, true, 3),
        ] {
            let row_badges: Vec<Vec<(String, Color)>> =
                visible.iter().map(|&i| row_pr_badges(&prs[i])).collect();
            let row_badge_width = row_badges
                .iter()
                .map(|badges| badges.iter().map(|(b, _)| b.width() + 2).sum::<usize>())
                .max()
                .unwrap_or(0);
            let columns = pr_list_columns_with_priority(
                &visible,
                &prs,
                items_width.saturating_sub((row_badge_width + agent_column_width) as u16),
                show_repo,
                false,
                &[],
            );
            let mut rendered_max = 0usize;
            for (pos, &i) in visible.iter().enumerate() {
                let mut lines = build_pr_list_lines_with_badges(
                    &prs[i],
                    ListRowContext {
                        always_show_labels: &[],
                        selected: pos == 0,
                        marked: false,
                        is_muted: false,
                        show_repo,
                        local_mode: false,
                        author_color: crate::ui::theme::white(),
                        user_colors: None,
                        columns,
                    },
                    &row_badges[pos],
                    row_badge_width,
                    if agent_column_width > 0 {
                        Span::raw("⚙ ")
                    } else {
                        Span::raw("")
                    },
                    "  ",
                );
                for line in &mut lines {
                    if !columns.compact {
                        line.spans.insert(2, Span::raw("  "));
                    }
                    rendered_max = rendered_max.max(line.width());
                }
            }
            rendered_max = rendered_max
                .max(group_header_line("Review", 2, false, items_width as usize).width());

            assert_eq!(
                pr_list_max_row_width(
                    columns,
                    row_badge_width,
                    agent_column_width,
                    show_repo,
                    &list_rows,
                    items_width as usize,
                ),
                rendered_max,
                "items_width={items_width} show_repo={show_repo} agent={agent_column_width}"
            );
        }
    }

    #[test]
    fn pr_list_draw_preserves_scroll_offset_and_h_scroll_max_across_jk() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let prs: Vec<PullRequest> = (1..=80)
            .map(|n| {
                let mut pr = crowded_pr();
                pr.number = n;
                pr.title = format!("feat(list): pull request #{n}");
                pr.updated_at = format!("2026-03-01T{:02}:{:02}:00Z", (80 - n) / 60, (80 - n) % 60);
                pr
            })
            .collect();
        app.set_pull_requests_for_test(prs);
        let mut terminal = Terminal::new(TestBackend::new(60, 15)).unwrap();

        terminal.draw(|frame| draw(frame, &app)).unwrap();
        let initial_h_max = app.list_h_scroll_max();
        assert!(initial_h_max > 0);
        assert_eq!(app.pr_list_state().offset(), 0);

        for _ in 0..30 {
            app.handle_key_for_test(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
            terminal.draw(|frame| draw(frame, &app)).unwrap();
        }
        assert!(app.pr_list_state().offset() > 0);
        assert_eq!(app.list_h_scroll_max(), initial_h_max);
        let selected_pr_number = app.pull_requests()[app.selected_index()].number;
        let buffer_text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(buffer_text.contains(&format!("pull request #{selected_pr_number}")));
    }

    #[test]
    #[ignore = "manual rendering benchmark"]
    fn measure_large_pr_list_draw() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};
        use std::time::Instant;

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let prs: Vec<PullRequest> = (1..=500)
            .map(|n| {
                let mut pr = crowded_pr();
                pr.number = n;
                pr.author = format!("author{}", n % 30);
                pr.title = format!("feat(scope{}): pull request #{n}", n % 12);
                pr
            })
            .collect();
        app.set_pull_requests_for_test(prs);
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();

        let mut samples = Vec::new();
        for _ in 0..50 {
            let start = Instant::now();
            app.handle_key_for_test(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
            terminal.draw(|frame| draw(frame, &app)).unwrap();
            samples.push(start.elapsed());
        }
        samples.sort();
        eprintln!(
            "pr_list_jk_500 median: {:?}, p95: {:?}",
            samples[samples.len() / 2],
            samples[(samples.len() * 95) / 100]
        );
    }

    #[test]
    fn selected_pr_row_cursor_uses_selection_cursor_color() {
        let pr = make_pr();
        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: true,
                marked: false,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::white(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );
        let cursor = &lines[0].spans[1];
        assert_eq!(cursor.content.as_ref(), selection_marker(true));
        assert_eq!(
            cursor.style.fg,
            Some(crate::ui::theme::selection_cursor_fg())
        );
        assert!(cursor.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn marked_pr_row_uses_vertical_bar_indicator() {
        let pr = make_pr();
        let lines = build_pr_list_lines(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: true,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::white(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
        );
        let mark = &lines[0].spans[0];
        assert_eq!(mark.content.as_ref(), "▎ ");
        assert_eq!(mark.style.fg, Some(crate::ui::theme::yellow()));
    }

    #[test]
    fn pr_row_style_distinguishes_marked_and_selected_rows() {
        assert_eq!(pr_row_style(false, false), None);
        assert_eq!(
            pr_row_style(true, false),
            Some(Style::default().bg(crate::ui::theme::selected_row_bg()))
        );
        assert_eq!(
            pr_row_style(false, true),
            Some(Style::default().bg(crate::ui::theme::marked_row_bg()))
        );
        assert_eq!(
            pr_row_style(true, true),
            Some(Style::default().bg(crate::ui::theme::marked_selected_row_bg()))
        );
    }

    #[test]
    fn agent_marker_keeps_a_gap_before_pr_number_and_compact_title() {
        let mut pr = make_pr();
        pr.number = 40950;
        pr.title = "fix(payment): handle timeout".to_string();

        let wide = build_pr_list_lines_with_badges(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::white(),
                user_colors: None,
                columns: PrListColumns::default(),
            },
            &[],
            0,
            Span::raw("\u{ec10} "),
            "  ",
        );
        let wide_text = flatten_line(&wide[0]);
        assert!(
            wide_text.contains("✗  ●  \u{ec10}   #40950"),
            "expected even 1-cell gaps between CI/PR/agent icons and a 2-cell gap before PR number: {wide_text}"
        );

        let compact = build_pr_list_lines_with_badges(
            &pr,
            ListRowContext {
                always_show_labels: &[],
                selected: false,
                marked: false,
                is_muted: false,
                show_repo: false,
                local_mode: false,
                author_color: crate::ui::theme::white(),
                user_colors: None,
                columns: PrListColumns {
                    compact: true,
                    title: 24,
                    ..PrListColumns::default()
                },
            },
            &[],
            0,
            Span::raw("\u{ec10} "),
            "  ",
        );
        let compact_text = flatten_line(&compact[0]);
        assert!(
            compact_text.contains("\u{ec10}  payment"),
            "expected a space between the 2-cell agent marker and compact title: {compact_text}"
        );
    }

    #[test]
    fn pr_list_places_sort_on_panel_border_and_keeps_top_header_for_navigation() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_pull_requests_for_test(vec![PullRequest::for_test("owner", "repo", 1)]);

        let mut terminal = Terminal::new(TestBackend::new(100, 14)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();

        let buf = terminal.backend().buffer();
        let row = |y: u16| -> String {
            (0..100)
                .map(|x| buf.cell((x, y)).unwrap().symbol())
                .collect()
        };
        assert!(!row(0).contains("sort "), "{}", row(0));
        assert!(row(1).contains("Pull Requests"), "{}", row(1));
        assert!(row(1).contains("sort updated"), "{}", row(1));
    }
}
