use crate::types::{PrStatePresentation as _, PullRequestPresentation as _};
pub(crate) mod ci_log;
mod clusters;
mod conversation;
pub(crate) mod diff_cursor_maps;
mod diff_shared;
mod file_list;
mod fold_preview;
mod helpers;
mod image_viewer;
mod markdown_preview;
mod moved_compare;
mod panel;
mod popups;
pub(crate) mod render_cache;
mod side_by_side;
pub(crate) use side_by_side::SideRibbonMode;
pub(crate) mod syntax;
mod table_images;
mod text_input;
pub(crate) use text_input::{VisualMove, body_height as text_input_body_height, visual_move};
mod unified;
#[cfg(test)]
pub(crate) use unified::{UnifiedColumnLayout, unified_column_layout};
pub(crate) use unified::{expanded_context_row_count, unified_column_layout_with_wrap};

#[allow(unused_imports)]
pub use markdown::ContentBlock;
pub use markdown::parse_blob_url;
pub(crate) use markdown::set_repo_base_url;
pub(crate) use markdown::{extract_commit_hashes, extract_urls};
pub(crate) use popups::{
    discussion_detail_viewport_height, draw_background_agent_stop_confirm, draw_close_confirm,
    draw_confirmation_popup, draw_draft_confirm, draw_leave_review_confirm, draw_merge_popup,
    render_text_input,
};

use std::rc::Rc;

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use crate::app::{App, LeaveReview};
use crate::markdown;
use crate::types::{CommitRange, DiffFocus, PrPanelView, Screen};
use crate::ui::popup::{FilterPopupOption, draw_filter_popup};

use helpers::FILE_LIST_PCT;

const NARROW_REVIEW_WIDTH: u16 = 100;

#[cfg(test)]
mod component_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn file_list_placeholder_names_the_pending_work() {
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        terminal
            .draw(|frame| draw_file_list_placeholder(frame, frame.area(), "Loading files...", true))
            .unwrap();
        let rows = (0..8)
            .map(|y| {
                (0..40)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        assert!(rows.iter().any(|row| row.contains("Loading files...")));
    }

    #[test]
    fn diff_views_render_changes_and_preserve_cursor_targets() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_diff_files_for_test(vec![crate::types::DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,2 +1,2 @@\n context\n-old value\n+new value",
            "modified",
        )]);

        for draw in [
            unified::draw_unified as fn(&mut Frame, &App, ratatui::layout::Rect),
            side_by_side::draw_side_by_side,
        ] {
            let mut terminal = Terminal::new(TestBackend::new(100, 16)).unwrap();
            terminal
                .draw(|frame| draw(frame, &app, frame.area()))
                .unwrap();
            let rows: Vec<String> = (0..16)
                .map(|y| {
                    (0..100)
                        .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                        .collect()
                })
                .collect();
            assert!(rows.iter().any(|row| row.contains("old value")), "{rows:?}");
            assert!(rows.iter().any(|row| row.contains("new value")), "{rows:?}");
            assert!(!app.diff_cursor_maps().diff_lines.is_empty());
        }
    }
}

pub(crate) fn review_pane_visibility(
    width: u16,
    sidebar_open: bool,
    focus: DiffFocus,
) -> (bool, bool) {
    if !sidebar_open {
        return (false, true);
    }
    if width < NARROW_REVIEW_WIDTH {
        return match focus {
            DiffFocus::FileList => (true, false),
            DiffFocus::DiffContent => (false, true),
        };
    }
    (true, true)
}

fn split_review_columns(content_area: Rect) -> (Rect, Rect) {
    let main_cols = Layout::horizontal([
        Constraint::Percentage(FILE_LIST_PCT),
        Constraint::Percentage(100 - FILE_LIST_PCT),
    ])
    .spacing(1)
    .split(content_area);
    (main_cols[0], main_cols[1])
}

pub(crate) fn review_diff_panel_width(content_width: u16, sidebar_open: bool) -> u16 {
    if !sidebar_open || content_width < NARROW_REVIEW_WIDTH {
        return content_width;
    }
    split_review_columns(Rect::new(0, 0, content_width, 1))
        .1
        .width
}

pub(crate) fn footer_status_text(
    bg_refreshing: bool,
    background_operation: Option<&str>,
    loading_label: Option<&str>,
    spinner: &str,
) -> Option<(String, Style)> {
    if let Some(operation) = background_operation {
        Some((
            format!("{spinner} {operation}"),
            Style::default().fg(crate::ui::theme::yellow()),
        ))
    } else if bg_refreshing {
        Some((
            format!("{spinner} Refreshing"),
            Style::default().fg(crate::ui::theme::yellow()),
        ))
    } else {
        loading_label.map(|label| {
            (
                format!("{spinner} {label}"),
                Style::default().fg(crate::ui::theme::yellow()),
            )
        })
    }
}

fn review_header_author_text(author: &str, is_local: bool) -> String {
    if is_local || author.is_empty() {
        String::new()
    } else {
        format!(" @{author}")
    }
}

struct ReviewHeaderRightSegment {
    spans: Vec<Span<'static>>,
    target: Option<crate::app::screen_links::ClickTarget>,
}

fn review_header_ci_pill(pr: &crate::types::PullRequest) -> Option<Span<'static>> {
    use crate::types::ChecksState;
    use crate::ui::icons::{CiIconKind, ci_symbol};

    if !pr.check_runs.is_empty() {
        let total = pr.check_runs.len();
        let failed = pr
            .check_runs
            .iter()
            .filter(|run| run.state == ChecksState::Failure)
            .count();
        if failed > 0 {
            return Some(Span::styled(
                format!("{} {failed}/{total}", ci_symbol(CiIconKind::Failure)),
                Style::default()
                    .fg(crate::ui::theme::red())
                    .add_modifier(Modifier::BOLD),
            ));
        }
        let running = pr.check_runs.iter().filter(|run| run.is_running()).count();
        if running > 0 {
            return Some(Span::styled(
                format!("{} {running}/{total}", ci_symbol(CiIconKind::Running)),
                Style::default().fg(crate::ui::theme::yellow()),
            ));
        }
        let pending = pr
            .check_runs
            .iter()
            .filter(|run| run.state == ChecksState::Pending)
            .count();
        if pending > 0 {
            return Some(Span::styled(
                format!("{} {pending}/{total}", ci_symbol(CiIconKind::Pending)),
                Style::default().fg(crate::ui::theme::blue()),
            ));
        }
        return Some(Span::styled(
            format!("{} {total}", ci_symbol(CiIconKind::Success)),
            Style::default().fg(crate::ui::theme::green()),
        ));
    }

    if pr.checks_state == ChecksState::Unknown {
        return None;
    }
    let (icon, color) = pr.checks_icon();
    Some(Span::styled(
        icon.trim().to_string(),
        Style::default().fg(color),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReviewHeaderDiffStats {
    impl_additions: u64,
    impl_deletions: u64,
    test_additions: u64,
    test_deletions: u64,
}

fn review_header_diff_stats(
    pr: &crate::types::PullRequest,
    diff_files: &[crate::types::DiffFile],
) -> Option<ReviewHeaderDiffStats> {
    let mut stats = ReviewHeaderDiffStats {
        impl_additions: 0,
        impl_deletions: 0,
        test_additions: 0,
        test_deletions: 0,
    };
    for file in diff_files {
        let added = file.added_count() as u64;
        let removed = file.removed_count() as u64;
        if file.is_test {
            stats.test_additions = stats.test_additions.saturating_add(added);
            stats.test_deletions = stats.test_deletions.saturating_add(removed);
        } else {
            stats.impl_additions = stats.impl_additions.saturating_add(added);
            stats.impl_deletions = stats.impl_deletions.saturating_add(removed);
        }
    }

    if stats.impl_additions > 0
        || stats.impl_deletions > 0
        || stats.test_additions > 0
        || stats.test_deletions > 0
    {
        return Some(stats);
    }

    if pr.additions > 0 || pr.deletions > 0 {
        return Some(ReviewHeaderDiffStats {
            impl_additions: pr.additions,
            impl_deletions: pr.deletions,
            test_additions: 0,
            test_deletions: 0,
        });
    }

    None
}

fn review_header_diff_stat_spans(stats: ReviewHeaderDiffStats) -> Vec<Span<'static>> {
    let muted = crate::ui::theme::muted();
    let push_counts = |spans: &mut Vec<Span<'static>>, additions: u64, deletions: u64| {
        spans.push(Span::styled(
            format!("+{additions}"),
            Style::default().fg(crate::ui::theme::green()),
        ));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!("-{deletions}"),
            Style::default().fg(crate::ui::theme::red()),
        ));
    };

    let has_impl = stats.impl_additions > 0 || stats.impl_deletions > 0;
    let has_test = stats.test_additions > 0 || stats.test_deletions > 0;
    let mut spans = Vec::new();
    match (has_impl, has_test) {
        (true, true) => {
            spans.push(Span::styled("impl ", muted));
            push_counts(&mut spans, stats.impl_additions, stats.impl_deletions);
            spans.push(Span::styled(" · ", muted));
            spans.push(Span::styled("test ", muted));
            push_counts(&mut spans, stats.test_additions, stats.test_deletions);
        }
        (false, true) => {
            spans.push(Span::styled("test ", muted));
            push_counts(&mut spans, stats.test_additions, stats.test_deletions);
        }
        (true, false) => {
            push_counts(&mut spans, stats.impl_additions, stats.impl_deletions);
        }
        (false, false) => {}
    }
    spans
}

fn review_header_right_segments(
    pr: &crate::types::PullRequest,
    diff_files: &[crate::types::DiffFile],
    is_local: bool,
) -> Vec<ReviewHeaderRightSegment> {
    let mut segments = Vec::new();
    if !is_local && let Some(ci_span) = review_header_ci_pill(pr) {
        segments.push(ReviewHeaderRightSegment {
            spans: vec![ci_span],
            target: Some(crate::app::screen_links::ClickTarget::ReviewOpenCi),
        });
    }
    if !is_local && pr.unresolved_threads_hydrated && pr.unresolved_review_thread_count > 0 {
        segments.push(ReviewHeaderRightSegment {
            spans: vec![Span::styled(
                format!(
                    "{} {}",
                    crate::ui::icons::unresolved_comment_symbol(),
                    pr.unresolved_review_thread_count
                ),
                Style::default()
                    .fg(syntax::fg_comment_header())
                    .add_modifier(Modifier::BOLD),
            )],
            target: Some(crate::app::screen_links::ClickTarget::ReviewOpenComments),
        });
    }
    if let Some(stats) = review_header_diff_stats(pr, diff_files) {
        segments.push(ReviewHeaderRightSegment {
            spans: review_header_diff_stat_spans(stats),
            target: None,
        });
    }
    segments
}

#[cfg(test)]
fn review_header_right_spans(
    pr: &crate::types::PullRequest,
    diff_files: &[crate::types::DiffFile],
    is_local: bool,
) -> Vec<Span<'static>> {
    let segments = review_header_right_segments(pr, diff_files, is_local);
    let mut spans = Vec::new();
    for (idx, segment) in segments.into_iter().enumerate() {
        if idx > 0 {
            spans.push(Span::raw("  "));
        }
        spans.extend(segment.spans);
    }
    if !spans.is_empty() {
        spans.push(Span::raw(" "));
    }
    spans
}

struct ReviewContextInput<'a> {
    is_local: bool,
    review_mode: bool,
    pending_comments: usize,
    commit_scope: Option<String>,
    file_type_filter: &'static str,
    language_filter: Option<&'a str>,
    hide_generated: bool,
    show_viewed: bool,
    show_comments: bool,
    hide_resolved: bool,
    ignore_whitespace: bool,
    show_whitespace: bool,
}

fn push_context_chip(out: &mut Vec<Span<'static>>, label: &str, color: ratatui::style::Color) {
    let chip = crate::ui::title_filter_chip(label, color);
    if out.is_empty() {
        out.push(Span::raw(" "));
        out.extend(chip.into_iter().skip(1));
    } else {
        out.extend(chip);
    }
}

fn review_context_strip_spans(input: &ReviewContextInput<'_>) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    if input.review_mode {
        let submit_verb = if input.is_local { "copy" } else { "submit" };
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!(
                "{} Review: {} pending",
                crate::ui::icons::pending_review_symbol(),
                input.pending_comments
            ),
            Style::default()
                .fg(syntax::fg_pending_header())
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" (R {submit_verb} · D discard)"),
            crate::ui::theme::muted(),
        ));
    }
    if let Some(scope) = input.commit_scope.as_deref()
        && !scope.is_empty()
    {
        push_context_chip(&mut spans, scope, crate::ui::theme::yellow());
    }
    if input.file_type_filter != "all" {
        push_context_chip(
            &mut spans,
            &format!("type {}", input.file_type_filter),
            crate::ui::theme::link(),
        );
    }
    if let Some(lang) = input.language_filter {
        push_context_chip(
            &mut spans,
            &format!("lang {lang}"),
            crate::ui::theme::link(),
        );
    }
    if input.hide_generated {
        push_context_chip(&mut spans, "No gen", crate::ui::theme::yellow());
    }
    if input.show_viewed {
        push_context_chip(&mut spans, "Viewed", crate::ui::theme::yellow());
    }
    if !input.show_comments {
        push_context_chip(&mut spans, "Comments off", crate::ui::theme::yellow());
    }
    if !input.hide_resolved {
        push_context_chip(&mut spans, "Resolved", crate::ui::theme::yellow());
    }
    if input.ignore_whitespace {
        push_context_chip(&mut spans, "Ignore ws", crate::ui::theme::gray());
    }
    if input.show_whitespace {
        push_context_chip(&mut spans, "Trailing ws", crate::ui::theme::gray());
    }
    spans
}

fn app_review_context_strip_spans(app: &App) -> Vec<Span<'static>> {
    let is_local = app.local_mode();
    let commit_scope = match app.commit_range() {
        CommitRange::All => None,
        CommitRange::Uncommitted if is_local => None,
        CommitRange::Uncommitted => Some("uncommitted".to_string()),
        CommitRange::Single(i) => app
            .pr_commits()
            .get(*i)
            .map(|c| format!("commit {}", c.short_sha)),
        CommitRange::SinceLastReview(_) => Some("since last review".to_string()),
    };
    review_context_strip_spans(&ReviewContextInput {
        is_local,
        review_mode: app.review_mode(),
        pending_comments: app.pending_review_comments().len(),
        commit_scope,
        file_type_filter: app.diff_filter().label(),
        language_filter: app.language_filter(),
        hide_generated: app.hide_generated(),
        show_viewed: !app.hide_viewed(),
        show_comments: app.show_line_comments(),
        hide_resolved: app.hide_resolved_comments(),
        ignore_whitespace: app.diff_ignore_whitespace(),
        show_whitespace: app.show_whitespace(),
    })
}

fn fit_review_context_spans(mut spans: Vec<Span<'static>>, max_width: usize) -> Vec<Span<'static>> {
    while spans
        .iter()
        .map(|span| helpers::display_width(span.content.as_ref()))
        .sum::<usize>()
        > max_width
    {
        if let Some(field_start) = spans
            .iter()
            .rposition(|span| span.content == crate::ui::theme::VERTICAL_SEPARATOR)
        {
            spans.truncate(field_start);
        } else {
            spans.pop();
        }
    }
    spans
}

fn show_loading_placeholders(diff_loading: bool, file_count: usize) -> bool {
    diff_loading && file_count == 0
}

fn draw_file_list_placeholder(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    text: &str,
    focused: bool,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(syntax::review_border(focused));
    frame.render_widget(
        Paragraph::new(text)
            .style(crate::ui::theme::muted())
            .alignment(Alignment::Center)
            .block(block),
        area,
    );
}

fn draw_filtered_empty_diff_pane(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(syntax::review_border(false));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let non_generated = app.diff_files().iter().filter(|f| !f.generated).count();
    let viewed = app
        .diff_files()
        .iter()
        .filter(|f| f.viewed && !f.generated)
        .count();
    let all_viewed = app.hide_viewed()
        && non_generated > 0
        && viewed == non_generated
        && app.search_query().is_empty();

    let (icon, icon_color, heading, subtitle) = if all_viewed {
        (
            crate::ui::icons::check_marker().to_string(),
            crate::ui::theme::green(),
            "All files viewed".to_string(),
            format!("{viewed}/{non_generated} files marked as viewed"),
        )
    } else if !app.search_query().is_empty() {
        (
            format!("{} ", crate::ui::icons::alert_symbol()),
            crate::ui::theme::yellow(),
            format!("No files matching \"{}\"", app.search_query()),
            format!("{} file(s) in this PR", app.diff_files().len()),
        )
    } else {
        (
            format!("{} ", crate::ui::icons::alert_symbol()),
            crate::ui::theme::yellow(),
            "No files match the active filters".to_string(),
            format!(
                "{} file(s) hidden by current filters",
                app.diff_files().len()
            ),
        )
    };

    let mut hints: Vec<(&str, &str)> = Vec::new();
    if !app.search_query().is_empty() {
        hints.push(("Esc", "clear search"));
    }
    if app.hide_viewed() {
        hints.push(("fv", "show viewed"));
    }
    if app.hide_generated() {
        hints.push(("fg", "show generated"));
    }
    hints.push(("f", "filter menu"));

    let mut hint_spans = Vec::new();
    for (idx, (key, label)) in hints.into_iter().enumerate() {
        if idx > 0 {
            hint_spans.push(Span::raw("   "));
        }
        hint_spans.push(Span::styled(
            format!("{key} "),
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ));
        hint_spans.push(Span::styled(label, crate::ui::theme::muted()));
    }

    let lines = vec![
        Line::from(vec![
            Span::styled(
                icon,
                Style::default().fg(icon_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                heading,
                Style::default()
                    .fg(crate::ui::theme::white())
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(subtitle, crate::ui::theme::muted())),
        Line::raw(""),
        Line::from(hint_spans),
    ];
    let pad = inner.height.saturating_sub(lines.len() as u16) / 2;
    let centered = Rect::new(
        inner.x,
        inner.y + pad,
        inner.width,
        inner.height.saturating_sub(pad),
    );
    frame.render_widget(
        Paragraph::new(Text::from(lines)).alignment(Alignment::Center),
        centered,
    );
}

pub fn draw(frame: &mut Frame, app: &App) {
    if app.image_viewer_url().is_some() {
        image_viewer::draw(frame, app);
        return;
    }

    let root = app.content_area(frame.area());
    frame.render_widget(Clear, root);

    let context_strip =
        fit_review_context_spans(app_review_context_strip_spans(app), root.width as usize);
    let show_context_strip = !context_strip.is_empty() && root.height >= 4;

    let (title_area, context_area, content_area, help_area) = if show_context_strip {
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(root);
        (chunks[0], Some(chunks[1]), chunks[2], chunks[3])
    } else {
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(root);
        (chunks[0], None, chunks[1], chunks[2])
    };

    let screen_width = title_area.width as usize;
    let mut header_click_regions: Vec<(Rect, crate::app::screen_links::ClickTarget)> = Vec::new();
    let title_line = match app.screen() {
        Screen::Review(idx) => {
            if let Some(pr) = app.pull_requests().get(*idx) {
                let dim = crate::ui::theme::text_muted();
                let is_local = app.local_mode();

                // === Left-side spans: back/brand + state + PR identity + title + author ===
                let mut left_spans: Vec<Span> = Vec::new();

                if !is_local {
                    let back_text = format!(" {} ", crate::ui::icons::back_chevron());
                    let back_w = helpers::display_width(&back_text) as u16;
                    left_spans.push(Span::styled(
                        back_text,
                        Style::default()
                            .fg(crate::ui::theme::cyan())
                            .add_modifier(Modifier::BOLD),
                    ));
                    if back_w > 0 && title_area.width > 0 {
                        header_click_regions.push((
                            Rect::new(title_area.x, title_area.y, back_w.min(title_area.width), 1),
                            crate::app::screen_links::ClickTarget::ReviewBack,
                        ));
                    }
                    if pr.state == crate::types::PrState::Open && pr.auto_merge_enabled {
                        left_spans.push(Span::styled(
                            crate::ui::icons::pr_state_marker(false, true),
                            Style::default().fg(crate::ui::theme::magenta()),
                        ));
                    }

                    left_spans.push(Span::styled(
                        format!("#{}", pr.number),
                        Style::default().fg(dim),
                    ));

                    if pr.state != crate::types::PrState::Open {
                        left_spans.push(Span::styled(
                            format!(" {}", pr.state.label()),
                            Style::default()
                                .fg(pr.state.color())
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else if pr.draft {
                        left_spans.push(Span::styled(
                            " draft",
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ));
                    }
                } else {
                    left_spans.push(Span::styled(
                        " rui",
                        Style::default()
                            .fg(crate::ui::theme::cyan())
                            .add_modifier(Modifier::BOLD),
                    ));
                    left_spans.push(Span::styled(
                        crate::ui::theme::VERTICAL_SEPARATOR,
                        crate::ui::theme::separator(),
                    ));
                    left_spans.push(Span::styled(
                        pr.head_ref_name.clone(),
                        Style::default().fg(dim),
                    ));
                    if !matches!(app.commit_range(), CommitRange::Single(_)) {
                        let mode_label = match app.local_diff_mode() {
                            crate::local::LocalDiffMode::MainBranch => " [base branch]",
                            crate::local::LocalDiffMode::Uncommitted => " [uncommitted]",
                        };
                        left_spans.push(Span::styled(
                            mode_label,
                            Style::default().fg(crate::ui::theme::gray()),
                        ));
                    }
                }

                // === Right-side spans: clickable PR facets (CI, Comments) + diff stats ===
                let right_segments = review_header_right_segments(pr, app.diff_files(), is_local);
                let mut right_spans: Vec<Span<'static>> = Vec::new();
                let mut right_targets: Vec<(usize, usize, crate::app::screen_links::ClickTarget)> =
                    Vec::new();
                let mut right_x = 0usize;
                for (seg_idx, segment) in right_segments.into_iter().enumerate() {
                    if seg_idx > 0 {
                        right_spans.push(Span::raw("  "));
                        right_x += 2;
                    }
                    let seg_w: usize = segment
                        .spans
                        .iter()
                        .map(|s| helpers::display_width(s.content.as_ref()))
                        .sum();
                    if let Some(target) = segment.target
                        && seg_w > 0
                    {
                        right_targets.push((right_x, seg_w, target));
                    }
                    right_x += seg_w;
                    right_spans.extend(segment.spans);
                }
                if !right_spans.is_empty() {
                    right_spans.push(Span::raw(" "));
                    right_x += 1;
                }
                let right_width = right_x;

                let author_span = review_header_author_text(&pr.author, is_local);
                let left_fixed_width: usize = left_spans
                    .iter()
                    .map(|s| helpers::display_width(s.content.as_ref()))
                    .sum::<usize>()
                    + 1 // space before title
                    + helpers::display_width(&author_span);

                let title_max = screen_width
                    .saturating_sub(left_fixed_width)
                    .saturating_sub(right_width)
                    .saturating_sub(2);

                let title_text = helpers::truncate_str(&pr.title, title_max);
                left_spans.push(Span::styled(
                    format!(" {title_text}"),
                    Style::default()
                        .fg(crate::ui::theme::white())
                        .add_modifier(ratatui::style::Modifier::BOLD),
                ));
                if !author_span.is_empty() {
                    left_spans.push(Span::styled(
                        author_span,
                        Style::default().fg(syntax::fg_comment_header()),
                    ));
                }

                let left_width: usize = left_spans
                    .iter()
                    .map(|s| helpers::display_width(s.content.as_ref()))
                    .sum();
                let fill = screen_width
                    .saturating_sub(left_width)
                    .saturating_sub(right_width);
                if fill > 0 {
                    left_spans.push(Span::raw(" ".repeat(fill)));
                }
                let right_start = left_width + fill;
                for (offset_x, width, target) in right_targets {
                    let abs_x = right_start + offset_x;
                    if abs_x < screen_width {
                        let clamped_w = (width as u16).min((screen_width - abs_x) as u16);
                        if clamped_w > 0 {
                            header_click_regions.push((
                                Rect::new(title_area.x + abs_x as u16, title_area.y, clamped_w, 1),
                                target,
                            ));
                        }
                    }
                }

                left_spans.extend(right_spans);
                Line::from(left_spans)
            } else {
                Line::from(" Diff")
            }
        }
        _ => Line::from(" Diff"),
    };
    let title_bar = Paragraph::new(title_line);
    frame.render_widget(title_bar, title_area);
    for (rect, target) in header_click_regions {
        app.register_click_region(rect, target);
    }

    if let Some(area) = context_area {
        frame.render_widget(Paragraph::new(Line::from(context_strip)), area);
    }
    let (show_file_list, show_diff) = review_pane_visibility(
        content_area.width,
        app.review_sidebar_open(),
        app.diff_focus(),
    );

    let preparing_file_list = app.file_list_preparing();
    let visible = if preparing_file_list {
        Rc::new(Vec::new())
    } else {
        app.visible_files()
    };
    let show_description = app.pr_panel_view() == PrPanelView::Conversation;

    if preparing_file_list
        || show_loading_placeholders(app.is_diff_loading(), app.diff_files().len())
    {
        let (file_area, diff_area) = if show_file_list && show_diff {
            let (file_col, diff_col) = split_review_columns(content_area);
            (Some(file_col), Some(diff_col))
        } else if show_file_list {
            (Some(content_area), None)
        } else {
            (None, Some(content_area))
        };

        if let Some(file_area) = file_area {
            draw_file_list_placeholder(
                frame,
                file_area,
                if preparing_file_list {
                    "Preparing file list..."
                } else {
                    "Loading files..."
                },
                app.diff_focus() == DiffFocus::FileList && !app.agent_terminal_focused(),
            );
        }

        if let Some(diff_area) = diff_area {
            if app.markdown_preview_open() {
                markdown_preview::draw_markdown_preview(frame, app, diff_area);
            } else if app.pr_panel_view() != PrPanelView::None {
                conversation::draw_conversation(frame, app, diff_area);
            } else {
                let right_block = Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(syntax::review_border(
                        app.diff_focus() == DiffFocus::DiffContent && !app.agent_terminal_focused(),
                    ));
                frame.render_widget(right_block, diff_area);
            }
        }
    } else if !show_description && app.diff_files().is_empty() {
        let empty_text = if app.local_mode() {
            "No changes.\n\nr refresh · Q quit"
        } else {
            "No diff data."
        };
        let empty = Paragraph::new(empty_text)
            .style(crate::ui::theme::muted())
            .alignment(Alignment::Center)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(syntax::review_border(false)),
            );
        frame.render_widget(empty, content_area);
    } else {
        let diff_area = if show_file_list && show_diff {
            let (file_col, diff_col) = split_review_columns(content_area);
            file_list::draw_file_list(frame, app, file_col);
            Some(diff_col)
        } else if show_file_list {
            file_list::draw_file_list(frame, app, content_area);
            None
        } else {
            Some(content_area)
        };

        if let Some(diff_area) = diff_area {
            if app.markdown_preview_open() {
                markdown_preview::draw_markdown_preview(frame, app, diff_area);
            } else if app.pr_panel_view() != PrPanelView::None {
                conversation::draw_conversation(frame, app, diff_area);
            } else if visible.is_empty() {
                draw_filtered_empty_diff_pane(frame, app, diff_area);
            } else {
                if app.renders_side_by_side(diff_area.width) {
                    side_by_side::draw_side_by_side(frame, app, diff_area);
                } else {
                    unified::draw_unified(frame, app, diff_area);
                }
                fold_preview::draw_fold_preview(frame, app, diff_area);
            }
        }
    }

    let vis_pos = visible
        .iter()
        .position(|&i| i == app.diff_file_index())
        .unwrap_or(0);
    let file_info = if app.markdown_preview_open() {
        "Preview".to_string()
    } else if app.pr_panel_view() != PrPanelView::None {
        "Overview".to_string()
    } else if visible.is_empty() {
        "0/0".to_string()
    } else {
        format!("{}/{}", vis_pos + 1, visible.len())
    };
    super::draw_footer_bar(frame, app, help_area, Some(file_info));

    if app.comment_editing() {
        popups::draw_comment_popup(frame, app);
    }

    if app.agent_instruction_popup() {
        super::draw_agent_instruction_popup(frame, app);
    }

    if app.review_summary_open() && !app.comment_editing() {
        popups::draw_review_summary(frame, app);
    }

    if app.submit_popup() {
        popups::draw_submit_popup(frame, app);
    }

    if app.draft_confirm() {
        popups::draw_draft_confirm(frame, app);
    }

    if app.merge_popup() {
        popups::draw_merge_popup(frame, app);
    }

    if app.close_confirm() {
        popups::draw_close_confirm(frame, app);
    }

    if app.background_agent_stop_confirm().is_some() {
        popups::draw_background_agent_stop_confirm(frame, app);
    }

    if app
        .leave_review_confirm()
        .is_some_and(|target| target != LeaveReview::App)
    {
        popups::draw_leave_review_confirm(frame, app);
    }

    if app.rerequest_confirm() {
        popups::draw_rerequest_confirm(frame, app);
    }

    if app.commit_selector_open() {
        popups::draw_commit_selector(frame, app);
    }

    if app.line_commit_popup_open() {
        popups::draw_line_commit_popup(frame, app);
    }

    if app.comment_list_open() {
        popups::draw_comment_list_popup(frame, app);
    }

    if app.global_search_open() {
        popups::draw_global_search_popup(frame, app);
    }

    if let Some(comparison) = app.moved_comparison() {
        moved_compare::draw(frame, app, comparison);
    }

    if app.definition_selector_open() {
        popups::draw_definition_selector(frame, app);
    }

    if app.reference_selector_open() {
        popups::draw_reference_selector(frame, app);
    }

    if app.symbol_outline_open() {
        popups::draw_symbol_outline(frame, app);
    }

    if app.reaction_selector_open() {
        popups::draw_reaction_selector(frame, app);
    }

    if app.ci_popup_open() {
        popups::draw_ci_popup(frame, app);
    }

    if app.url_selector_open() {
        popups::draw_url_selector(frame, app);
    }

    if app.diff_filter_popup() {
        draw_diff_filter_popup(frame, app);
    }

    if app.language_filter_popup() {
        draw_language_filter_popup(frame, app);
    }

    if app.list_action_popup() {
        super::list::draw_list_action_popup(frame, app);
    }

    if app.label_editor().is_some() {
        super::labels::draw(frame, app);
    }

    if app.help_open() {
        super::draw_help(frame, app);
    }

    if app.leave_review_confirm() == Some(LeaveReview::App) {
        popups::draw_leave_review_confirm(frame, app);
    }

    super::fetch_remote::draw(frame, app);
}

fn draw_diff_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::DiffFilter;

    let options = app
        .diff_filter_popup_options()
        .into_iter()
        .enumerate()
        .map(|(index, (label, filter))| {
            let color = if index == 0 {
                crate::ui::theme::cyan()
            } else {
                match filter {
                    DiffFilter::All => crate::ui::theme::white(),
                    DiffFilter::Impl => crate::ui::theme::link(),
                    DiffFilter::Tests => crate::ui::theme::yellow(),
                }
            };
            FilterPopupOption {
                label,
                color,
                active: app.diff_filter() == filter,
            }
        })
        .collect::<Vec<_>>();
    let (scroll, rows) = draw_filter_popup(
        frame,
        app.content_area(frame.area()),
        " File Type Filter ",
        32,
        &options,
        app.diff_filter_popup_index(),
        false,
        app.popup_list_scroll(),
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

fn draw_language_filter_popup(frame: &mut Frame, app: &App) {
    let options = app
        .language_filter_popup_options()
        .iter()
        .map(|language| FilterPopupOption {
            label: language
                .clone()
                .unwrap_or_else(|| "All Languages".to_string()),
            color: if language.is_none() {
                crate::ui::theme::cyan()
            } else {
                crate::ui::theme::link()
            },
            active: app.language_filter() == language.as_deref(),
        })
        .collect::<Vec<_>>();
    let (scroll, rows) = draw_filter_popup(
        frame,
        app.content_area(frame.area()),
        " Language Filter ",
        32,
        &options,
        app.language_filter_popup_index(),
        false,
        app.popup_list_scroll(),
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

#[cfg(test)]
mod tests {
    use super::helpers;
    use super::{
        ReviewContextInput, fit_review_context_spans, footer_status_text,
        review_context_strip_spans, review_header_author_text, review_pane_visibility,
        show_loading_placeholders,
    };
    use crate::types::DiffFocus;

    fn default_context_input() -> ReviewContextInput<'static> {
        ReviewContextInput {
            is_local: false,
            review_mode: false,
            pending_comments: 0,
            commit_scope: None,
            file_type_filter: "all",
            language_filter: None,
            hide_generated: false,
            show_viewed: false,
            show_comments: true,
            hide_resolved: true,
            ignore_whitespace: false,
            show_whitespace: false,
        }
    }

    #[test]
    fn hydrated_files_are_visible_while_remaining_review_data_loads() {
        assert!(show_loading_placeholders(true, 0));
        assert!(!show_loading_placeholders(true, 1));
        assert!(!show_loading_placeholders(false, 0));
    }

    #[test]
    fn review_header_author_text_shows_author_outside_local_mode() {
        assert_eq!(review_header_author_text("alice", false), " @alice");
        assert_eq!(review_header_author_text("alice", true), "");
        assert_eq!(review_header_author_text("", false), "");
    }

    #[test]
    fn footer_status_text_prioritizes_github_operation() {
        assert_eq!(
            footer_status_text(true, Some("Posting comment"), None, "◦")
                .unwrap()
                .0,
            "◦ Posting comment"
        );
        assert_eq!(
            footer_status_text(true, None, None, "◦").unwrap().0,
            "◦ Refreshing"
        );
        assert!(footer_status_text(false, None, None, "◦").is_none());
    }

    #[test]
    fn footer_status_text_shows_nonblocking_loading() {
        assert_eq!(
            footer_status_text(false, None, Some("Loading diff"), "◦",)
                .unwrap()
                .0,
            "◦ Loading diff"
        );
    }

    #[test]
    fn review_context_strip_is_empty_in_default_state_and_prioritizes_review_mode() {
        assert!(review_context_strip_spans(&default_context_input()).is_empty());

        let spans = review_context_strip_spans(&ReviewContextInput {
            review_mode: true,
            pending_comments: 2,
            commit_scope: Some("commit 1234567".to_string()),
            file_type_filter: "impl",
            language_filter: Some("Rust"),
            hide_generated: true,
            show_viewed: true,
            show_comments: false,
            hide_resolved: false,
            ignore_whitespace: true,
            show_whitespace: true,
            ..default_context_input()
        });
        let text = spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();

        assert!(text.starts_with(" ● Review: 2 pending (R submit · D discard)"));
        assert!(text.contains("commit 1234567"));
        assert!(text.contains("type impl"));
        assert!(text.contains("lang Rust"));
        assert!(text.contains("No gen"));
        assert!(text.contains("Viewed"));
        assert!(text.contains("Comments off"));
        assert!(text.contains("Resolved"));
        assert!(text.contains("Ignore ws"));
        assert!(text.contains("Trailing ws"));
        assert!(spans.iter().any(|span| {
            span.content.contains("Review: 2 pending")
                && span.style.fg == Some(super::syntax::fg_pending_header())
        }));
    }

    #[test]
    fn review_context_strip_uses_copy_verb_in_local_mode() {
        let spans = review_context_strip_spans(&ReviewContextInput {
            is_local: true,
            review_mode: true,
            pending_comments: 3,
            ..default_context_input()
        });
        let text: String = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(text, " ● Review: 3 pending (R copy · D discard)");

        let nerd_text: String =
            crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
                review_context_strip_spans(&ReviewContextInput {
                    is_local: true,
                    review_mode: true,
                    pending_comments: 3,
                    ..default_context_input()
                })
                .into_iter()
                .map(|span| span.content.into_owned())
                .collect()
            });
        assert_eq!(
            nerd_text,
            " \u{ec0e} Review: 3 pending (R copy · D discard)"
        );
    }

    #[test]
    fn review_context_strip_never_exceeds_budget_or_cuts_a_chip_field() {
        let cases = [
            ReviewContextInput {
                hide_resolved: false,
                ignore_whitespace: true,
                ..default_context_input()
            },
            ReviewContextInput {
                file_type_filter: "tests",
                hide_generated: true,
                show_comments: false,
                ..default_context_input()
            },
            ReviewContextInput {
                review_mode: true,
                pending_comments: 4,
                commit_scope: Some("commit abcdef1".to_string()),
                ignore_whitespace: true,
                show_whitespace: true,
                ..default_context_input()
            },
        ];

        for input in cases {
            let full = review_context_strip_spans(&input);
            let full_text: String = full.iter().map(|s| s.content.as_ref()).collect();
            let field_boundaries: Vec<usize> = full_text
                .match_indices(" │ ")
                .map(|(index, _)| helpers::display_width(&full_text[..index]))
                .chain(std::iter::once(helpers::display_width(&full_text)))
                .collect();

            for budget in 0..=helpers::display_width(&full_text) + 2 {
                let fitted = fit_review_context_spans(full.clone(), budget);
                let fitted_text: String = fitted.iter().map(|s| s.content.as_ref()).collect();
                let fitted_width = helpers::display_width(&fitted_text);

                assert!(
                    fitted_width <= budget,
                    "budget: {budget}, text: {fitted_text:?}"
                );
                assert!(full_text.starts_with(&fitted_text));
                if !fitted_text.is_empty() && budget >= field_boundaries[0] {
                    assert!(
                        field_boundaries.contains(&fitted_width),
                        "field was cut at budget {budget}: {fitted_text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn review_header_right_spans_include_ci_and_unresolved_badges_before_diff_stats() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 12);
        pr.additions = 42;
        pr.deletions = 8;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 3;

        let spans = super::review_header_right_spans(&pr, &[], false);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "● 3  +42 -8 ");

        pr.checks_state = crate::types::ChecksState::Failure;
        pr.check_runs = vec![
            crate::types::CheckRun {
                name: "ci/test".to_string(),
                status: "COMPLETED".to_string(),
                conclusion: "FAILURE".to_string(),
                state: crate::types::ChecksState::Failure,
                details_url: String::new(),
                output_summary: String::new(),
                started_at: None,
                completed_at: None,
            },
            crate::types::CheckRun {
                name: "ci/lint".to_string(),
                status: "COMPLETED".to_string(),
                conclusion: "SUCCESS".to_string(),
                state: crate::types::ChecksState::Success,
                details_url: String::new(),
                output_summary: String::new(),
                started_at: None,
                completed_at: None,
            },
        ];
        let with_ci: String = super::review_header_right_spans(&pr, &[], false)
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(with_ci, "✗ 1/2  ● 3  +42 -8 ");

        let local_spans = super::review_header_right_spans(&pr, &[], true);
        let local_text: String = local_spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(local_text, "+42 -8 ");

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let nerd_spans = super::review_header_right_spans(&pr, &[], false);
            let nerd_text: String = nerd_spans.iter().map(|s| s.content.as_ref()).collect();
            assert_eq!(nerd_text, "\u{ea76} 1/2  \u{ec0a} 3  +42 -8 ");
        });
    }

    #[test]
    fn review_header_right_spans_splits_implementation_and_test_diff_stats() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 12);
        pr.additions = 5;
        pr.deletions = 2;
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 1;

        let files = vec![
            crate::types::DiffFile::from_patch(
                "src/lib.rs",
                "@@ -1,2 +1,4 @@\n context\n-old\n+new 1\n+new 2\n+new 3",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "tests/lib_test.rs",
                "@@ -1,2 +1,3 @@\n context\n-old test\n+new test 1\n+new test 2",
                "modified",
            ),
        ];

        let spans = super::review_header_right_spans(&pr, &files, false);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "✓  ● 1  impl +3 -1 · test +2 -1 ");

        let span_style = |needle: &str| {
            spans
                .iter()
                .find(|s| s.content.as_ref() == needle)
                .map(|s| s.style)
        };
        assert_eq!(span_style("impl "), Some(crate::ui::theme::muted()));
        assert_eq!(span_style(" · "), Some(crate::ui::theme::muted()));
        assert_eq!(span_style("test "), Some(crate::ui::theme::muted()));
        assert_eq!(
            span_style("+3"),
            Some(ratatui::style::Style::default().fg(crate::ui::theme::green()))
        );
        assert_eq!(
            span_style("-1"),
            Some(ratatui::style::Style::default().fg(crate::ui::theme::red()))
        );
    }

    #[test]
    fn review_header_right_spans_shows_plain_total_without_test_changes() {
        let pr = crate::types::PullRequest::for_test("owner", "repo", 12);
        let files = vec![crate::types::DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,2 +1,4 @@\n context\n-old\n+new 1\n+new 2\n+new 3",
            "modified",
        )];

        let spans = super::review_header_right_spans(&pr, &files, true);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "+3 -1 ");
    }

    #[test]
    fn review_header_right_spans_labels_test_only_changes() {
        let pr = crate::types::PullRequest::for_test("owner", "repo", 12);
        let files = vec![crate::types::DiffFile::from_patch(
            "tests/lib_test.rs",
            "@@ -1,2 +1,4 @@\n context\n-old\n+new 1\n+new 2\n+new 3",
            "modified",
        )];

        let spans = super::review_header_right_spans(&pr, &files, true);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "test +3 -1 ");
    }

    #[test]
    fn review_header_right_spans_respects_custom_is_test_flag() {
        let pr = crate::types::PullRequest::for_test("owner", "repo", 12);
        let mut custom_test = crate::types::DiffFile::from_patch(
            "fixtures/check.rs",
            "@@ -1 +1,2 @@\n-a\n+b\n+c",
            "modified",
        );
        custom_test.is_test = true;
        let mut negated_test = crate::types::DiffFile::from_patch(
            "tests/helper.rs",
            "@@ -1,2 +1 @@\n-x\n-y\n+z",
            "modified",
        );
        negated_test.is_test = false;

        let spans = super::review_header_right_spans(&pr, &[custom_test, negated_test], true);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "impl +1 -2 · test +2 -1 ");
    }

    #[test]
    fn review_header_right_spans_falls_back_to_pr_totals_when_diff_files_have_no_counts() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 12);
        pr.additions = 20;
        pr.deletions = 5;
        let status_only = vec![crate::types::DiffFile::from_status(
            "assets/logo.png",
            "modified",
        )];

        let spans = super::review_header_right_spans(&pr, &status_only, false);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "+20 -5 ");
    }

    #[test]
    fn review_header_draw_renders_split_impl_and_test_diff_stats() {
        use crate::app::App;
        use crate::app::screen_links::ClickTarget;
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 42);
        pr.title = "Split diff stats".to_string();
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 2;
        pr.additions = 5;
        pr.deletions = 2;
        app.set_pull_requests_for_test(vec![pr]);
        app.set_diff_files_for_test(vec![
            crate::types::DiffFile::from_patch(
                "src/main.rs",
                "@@ -1 +1,3 @@\n-old\n+a\n+b\n+c",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "tests/main_test.rs",
                "@@ -1 +1,2 @@\n-old\n+x\n+y",
                "modified",
            ),
        ]);
        app.set_review_screen_for_test(DiffFocus::DiffContent);

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();

        let row0: String = (0..100)
            .map(|x| terminal.backend().buffer().cell((x, 0)).unwrap().symbol())
            .collect();
        assert!(row0.contains("impl +3 -1 · test +2 -1"), "{row0:?}");

        let col_of = |needle: &str| {
            let byte_idx = row0.find(needle).unwrap();
            unicode_width::UnicodeWidthStr::width(&row0[..byte_idx]) as u16
        };
        assert_eq!(
            app.click_target_at(col_of("✓"), 0),
            Some(ClickTarget::ReviewOpenCi)
        );
        assert_eq!(
            app.click_target_at(col_of("● 2"), 0),
            Some(ClickTarget::ReviewOpenComments)
        );
    }

    #[test]
    fn review_header_scopes_back_click_to_chevron_and_exposes_ci_and_comment_targets() {
        use crate::app::App;
        use crate::app::screen_links::ClickTarget;
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 42);
        pr.title = "Improve review layout".to_string();
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 2;
        pr.additions = 10;
        pr.deletions = 4;
        app.set_pull_requests_for_test(vec![pr]);
        app.set_review_screen_for_test(DiffFocus::DiffContent);

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();

        // Back chevron region triggers ReviewBack, while clicking the PR title does not.
        assert_eq!(app.click_target_at(1, 0), Some(ClickTarget::ReviewBack));
        assert_eq!(app.click_target_at(20, 0), None);

        let row0: String = (0..100)
            .map(|x| terminal.backend().buffer().cell((x, 0)).unwrap().symbol())
            .collect();
        let col_of = |needle: &str| {
            let byte_idx = row0.find(needle).unwrap();
            unicode_width::UnicodeWidthStr::width(&row0[..byte_idx]) as u16
        };
        let ci_col = col_of("✓");
        let comments_col = col_of("● 2");
        assert_eq!(
            app.click_target_at(ci_col, 0),
            Some(ClickTarget::ReviewOpenCi)
        );
        assert_eq!(
            app.click_target_at(comments_col, 0),
            Some(ClickTarget::ReviewOpenComments)
        );
    }

    #[test]
    fn narrow_review_shows_only_the_focused_pane() {
        assert_eq!(
            review_pane_visibility(99, true, DiffFocus::FileList),
            (true, false)
        );
        assert_eq!(
            review_pane_visibility(99, true, DiffFocus::DiffContent),
            (false, true)
        );
        assert_eq!(
            review_pane_visibility(100, true, DiffFocus::DiffContent),
            (true, true)
        );
        assert_eq!(
            review_pane_visibility(99, false, DiffFocus::FileList),
            (false, true)
        );
    }

    #[test]
    fn filtered_empty_diff_pane_celebrates_when_all_files_are_viewed() {
        use crate::app::App;
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut file =
            crate::types::DiffFile::from_patch("src/main.rs", "@@ -1 +1 @@\n-a\n+b", "modified");
        file.viewed = true;
        app.set_diff_files_for_test(vec![file]);

        let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
        terminal
            .draw(|frame| super::draw_filtered_empty_diff_pane(frame, &app, frame.area()))
            .unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("╭"));
        assert!(rendered.contains("filter menu"));
    }
}
