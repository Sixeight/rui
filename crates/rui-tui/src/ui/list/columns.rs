use super::*;

/// Display widths shared by every visible row so each element starts at the
/// same column. A width of 0 means "render at natural width" outside compact
/// rows, where zero-width columns are omitted.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct PrListColumns {
    pub(super) repo: usize,
    pub(super) number: usize,
    pub(super) commit_type: usize,
    pub(super) scope: usize,
    pub(super) title: usize,
    pub(super) branch: usize,
    pub(super) author: usize,
    /// Tail columns. A width of 0 means no visible row has that element, so the
    /// column is dropped entirely instead of eating space.
    pub(super) assignees: usize,
    pub(super) review: usize,
    pub(super) additions: usize,
    pub(super) deletions: usize,
    pub(super) comments: usize,
    /// Labels are the last column, so nothing has to line up after them: this
    /// width only reserves room against the title budget.
    pub(super) labels: usize,
    /// Narrow rows keep the original PR title intact instead of splitting its
    /// conventional prefix into separate columns.
    pub(super) compact: bool,
    /// How many columns of `TAIL_DROP_ORDER` are left out to keep the title
    /// readable.
    pub(super) dropped: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TailColumn {
    Labels,
    Branch,
    Assignees,
    Comments,
    Deletions,
    Additions,
}

/// Least useful first; the title outranks every column here.
pub(super) const TAIL_DROP_ORDER: [TailColumn; 6] = [
    TailColumn::Labels,
    TailColumn::Branch,
    TailColumn::Assignees,
    TailColumn::Comments,
    TailColumn::Deletions,
    TailColumn::Additions,
];

impl PrListColumns {
    pub(super) fn shows(&self, column: TailColumn) -> bool {
        !TAIL_DROP_ORDER[..self.dropped].contains(&column)
    }

    fn shown_width(&self, column: TailColumn, width: usize) -> usize {
        if self.shows(column) { width } else { 0 }
    }
}

pub(super) const MIN_TITLE_WIDTH: usize = 20;
pub(super) const BRANCH_COLUMN_MAX: usize = 32;
/// How much of the row labels may claim before the rest becomes a `+N` count.
pub(super) const LABELS_COLUMN_MAX: usize = 24;
pub(super) const DATE_WIDTH: usize = 8;

#[cfg(test)]
pub(super) fn pr_list_columns(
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

pub(super) fn decimal_digits(mut n: u64) -> usize {
    let mut digits = 1;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

pub(super) fn assignee_group_width(pr: &crate::types::PullRequest) -> usize {
    if pr.assignees.is_empty() || pr.assignees.iter().all(|a| a == &pr.author) {
        return 0;
    }
    spans_width(&assignee_group(pr, None))
}

pub(super) fn review_group_width(pr: &crate::types::PullRequest, local_mode: bool) -> usize {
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

pub(super) fn comments_group_width(pr: &crate::types::PullRequest) -> usize {
    if pr.state == crate::types::PrState::Open
        && pr.is_author
        && pr.unresolved_review_thread_count > 0
    {
        spans_width(&comments_group(pr))
    } else {
        0
    }
}

pub(super) fn pr_list_columns_with_priority(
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

pub(super) struct PrListColumnsCache {
    pub(super) visible: std::rc::Rc<Vec<usize>>,
    pub(super) pr_version: usize,
    pub(super) pr_status_generation: usize,
    pub(super) items_width: u16,
    pub(super) show_repo: bool,
    pub(super) local_mode: bool,
    pub(super) agent_column_width: usize,
    pub(super) always_show_labels: Vec<String>,
    pub(super) row_badges: std::rc::Rc<PrRowBadges>,
    pub(super) row_badge_width: usize,
    pub(super) columns: PrListColumns,
}

pub(super) struct PrListDerived {
    pub(super) common_repo: Option<String>,
    pub(super) stack_connectors: std::rc::Rc<HashMap<usize, &'static str>>,
    pub(super) visible_pos_by_pr: std::rc::Rc<HashMap<usize, usize>>,
}

pub(super) struct PrListDerivedCache {
    pub(super) visible: std::rc::Rc<Vec<usize>>,
    pub(super) pr_version: usize,
    pub(super) show_pr_history: bool,
    pub(super) common_repo: Option<String>,
    pub(super) stack_connectors: std::rc::Rc<HashMap<usize, &'static str>>,
    pub(super) visible_pos_by_pr: std::rc::Rc<HashMap<usize, usize>>,
}

thread_local! {
    pub(super) static PR_LIST_DERIVED_CACHE: std::cell::RefCell<Option<PrListDerivedCache>> =
        const { std::cell::RefCell::new(None) };
    pub(super) static PR_LIST_COLUMNS_CACHE: std::cell::RefCell<Option<PrListColumnsCache>> =
        const { std::cell::RefCell::new(None) };
}

pub(super) fn cached_pr_list_derived(
    visible: &std::rc::Rc<Vec<usize>>,
    app: &App,
) -> PrListDerived {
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

pub(super) fn pr_list_row_height(
    position: usize,
    row: &crate::app::pr_sections::PrListRow,
) -> usize {
    match row {
        crate::app::pr_sections::PrListRow::Pr(_) => 1,
        crate::app::pr_sections::PrListRow::Group { .. } if position == 0 => 1,
        crate::app::pr_sections::PrListRow::Group { .. } => 2,
    }
}

pub(super) fn pr_list_visible_bounds(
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
pub(super) fn pr_list_max_row_width_with_flat(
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
pub(super) fn pr_list_max_row_width(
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
pub(super) fn cached_pr_list_columns(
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
