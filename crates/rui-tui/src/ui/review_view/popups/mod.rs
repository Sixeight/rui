use mat::ImagePlacement;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph},
};

use crate::app::{App, ImageState, LeaveReview};
use crate::types::{
    CheckRunPresentation as _, CommentTarget, CommitRange, MergeFocus, MergeMethod, ReviewEvent,
    SubmitFocus,
};
use crate::ui::Screen;
use crate::ui::popup::{
    PopupAccent, dim_style, focused_chip_style, input_spans, large_popup_inner_width,
    large_popup_size, normal_style, popup_help, render_popup_shell, render_popup_shell_with_area,
    search_prompt_span, selected_style, selection_marker, selection_scroll_offset, tall_popup_size,
};

use super::ci_log::CiLogFoldState;
use super::conversation::{
    extract_code_context, format_reactions, image_slot_rows, image_slot_rows_for_state,
    render_image_overlays,
};
use super::helpers::{card_header, scroll_line_horizontal, truncate_str, wrap_line};
use super::markdown::{
    ContentBlock, VIDEO_HEIGHT, cached_markdown_to_content_blocks, cached_markdown_to_lines,
    is_rendered_table_line, markdown_to_lines, replace_emoji_shortcodes,
};
use super::syntax::{
    bg_added, bg_context, bg_removed, cursor_bg, fg_code_quote_bar, fg_comment_bar,
    fg_comment_header, fg_line_number, fg_markdown_body, fg_panel_separator, find_syntax,
    highlight_code_snippet_lines, highlight_content, highlight_context,
};
use super::text_input;
use super::{helpers, table_images};

mod ci;
mod comment_editor;
mod commits;
mod confirm;
mod discussion;
mod merge;
mod review_summary;
mod selectors;

pub(super) use ci::draw_ci_popup;
pub(crate) use comment_editor::render_text_input;
pub(super) use comment_editor::{draw_comment_popup, draw_submit_popup};
pub(super) use commits::{draw_commit_selector, draw_line_commit_popup};
pub(super) use confirm::draw_rerequest_confirm;
pub(crate) use confirm::{
    draw_background_agent_stop_confirm, draw_close_confirm, draw_confirmation_popup,
    draw_draft_confirm, draw_leave_review_confirm,
};
pub(super) use discussion::draw_comment_list_popup;
pub(crate) use merge::draw_merge_popup;
pub(super) use review_summary::draw_review_summary;
pub(super) use selectors::{
    draw_definition_selector, draw_global_search_popup, draw_reaction_selector,
    draw_reference_selector, draw_symbol_outline, draw_url_selector,
};

#[cfg(test)]
use ci::*;
#[cfg(test)]
use comment_editor::*;
#[cfg(test)]
use commits::*;
#[cfg(test)]
use confirm::*;
#[cfg(test)]
use discussion::*;
#[cfg(test)]
use merge::*;
#[cfg(test)]
use review_summary::*;
#[cfg(test)]
use selectors::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DiscussionPanes {
    list: Option<Rect>,
    detail: Rect,
}

fn discussion_panes(inner: Rect) -> DiscussionPanes {
    if inner.height < 8 {
        return DiscussionPanes {
            list: None,
            detail: inner,
        };
    }
    if inner.width >= 88 && inner.height >= 12 {
        let chunks = Layout::horizontal([Constraint::Percentage(34), Constraint::Percentage(66)])
            .spacing(1)
            .split(inner);
        DiscussionPanes {
            list: Some(chunks[0]),
            detail: chunks[1],
        }
    } else {
        let list_height = 5.min(inner.height.saturating_sub(1));
        let chunks =
            Layout::vertical([Constraint::Length(list_height), Constraint::Min(1)]).split(inner);
        DiscussionPanes {
            list: Some(chunks[0]),
            detail: chunks[1],
        }
    }
}

fn discussion_detail_end(line_count: usize, visible_height: usize, cursor_mode: bool) -> usize {
    if cursor_mode {
        line_count.saturating_sub(1)
    } else {
        line_count.saturating_sub(visible_height)
    }
}

fn detail_window(
    lines: &[Line<'static>],
    visible_height: usize,
    scroll: usize,
) -> Vec<Line<'static>> {
    if visible_height == 0 {
        return Vec::new();
    }
    let start = scroll.min(lines.len().saturating_sub(visible_height));
    lines
        .iter()
        .skip(start)
        .take(visible_height)
        .cloned()
        .collect()
}

fn discussion_panel_inner(area: Rect) -> Rect {
    Block::default().borders(Borders::ALL).inner(area)
}

pub(crate) fn discussion_detail_viewport_height(area: Rect) -> usize {
    let (popup_width, popup_height) = large_popup_size(area);
    let popup = Rect::new(0, 0, popup_width, popup_height);
    let inner = Block::default().borders(Borders::ALL).inner(popup);
    let panes = discussion_panes(inner);
    discussion_panel_inner(panes.detail).height as usize
}

fn discussion_panel_border_style(focused: bool) -> Style {
    if focused {
        Style::default()
            .fg(crate::ui::theme::cyan())
            .add_modifier(Modifier::BOLD)
    } else {
        crate::ui::theme::panel_border(false)
    }
}

fn render_discussion_list(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    title: &'static str,
    lines: &[Line<'static>],
    selected: usize,
    focused: bool,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .border_style(discussion_panel_border_style(focused));
    let inner = discussion_panel_inner(area);
    frame.render_widget(block, area);
    let start = selection_scroll_offset(
        app.discussion_list_scroll(),
        selected,
        lines.len(),
        inner.height as usize,
    );
    app.set_discussion_list_scroll(start);
    app.set_popup_list_rows(inner.height as usize);
    let visible = lines
        .iter()
        .skip(start)
        .take(inner.height as usize)
        .cloned()
        .map(|line| scroll_line_horizontal(line, app.discussion_list_h_scroll()))
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(visible), inner);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        area,
        lines.len(),
        inner.height as usize,
        start,
        focused,
    );
}

fn render_discussion_detail(
    frame: &mut Frame,
    area: Rect,
    title: &'static str,
    lines: &[Line<'static>],
    scroll: usize,
    focused: bool,
) {
    render_discussion_detail_base(frame, area, title, lines, scroll, focused);
}

struct DetailImageRender<'a> {
    app: &'a App,
    image_positions: &'a [ImagePlacement],
}

fn render_discussion_detail_with_images(
    frame: &mut Frame,
    area: Rect,
    title: &'static str,
    lines: &[Line<'static>],
    scroll: usize,
    focused: bool,
    image_render: DetailImageRender<'_>,
) {
    let inner = discussion_panel_inner(area);
    image_render
        .app
        .set_markdown_details_popup_lines(lines.len());
    let cursor = scroll.min(lines.len().saturating_sub(1));
    let has_details = image_render.app.markdown_details_popup_has_rows();
    let scroll = if has_details {
        cursor.saturating_sub((inner.height as usize).saturating_sub(1))
    } else {
        scroll.min(lines.len().saturating_sub(inner.height as usize))
    };
    let selected_lines = (has_details && focused).then(|| {
        let mut lines = lines.to_vec();
        if let Some(line) = lines.get_mut(cursor) {
            *line = line.clone().style(Style::default().bg(cursor_bg()));
        }
        lines
    });
    render_discussion_detail_base(
        frame,
        area,
        title,
        selected_lines.as_deref().unwrap_or(lines),
        scroll,
        focused,
    );
    render_image_overlays(
        frame,
        image_render.app,
        image_render.image_positions,
        inner,
        scroll,
    );
}

fn render_discussion_detail_base(
    frame: &mut Frame,
    area: Rect,
    title: &'static str,
    lines: &[Line<'static>],
    scroll: usize,
    focused: bool,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .border_style(discussion_panel_border_style(focused));
    let inner = discussion_panel_inner(area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(detail_window(lines, inner.height as usize, scroll)),
        inner,
    );
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        area,
        lines.len(),
        inner.height as usize,
        scroll,
        focused,
    );
}

/// Richest of these help lines that fits the popup.
///
/// The help is drawn on the bottom border, where ratatui truncates an overlong
/// line without a word — so on a narrow terminal the last hints would silently
/// vanish. Candidates go from most to least verbose.
fn fit_popup_help(popup_w: u16, candidates: &[&[(&str, &str)]]) -> String {
    let budget = popup_w.saturating_sub(2) as usize;
    let mut shortest = String::new();
    for parts in candidates {
        shortest = popup_help(parts);
        if super::helpers::display_width(&shortest) <= budget {
            return shortest;
        }
    }
    // Nothing fits — a terminal this narrow cannot hold even the last hint. Cut
    // it ourselves so the ellipsis says so.
    truncate_str(&shortest, budget)
}

fn author_mention(author: &str) -> String {
    format!("@{}", author.trim_start_matches('@'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::ci::{AnnotationLevel, CiAnnotation, CiAnnotationMap};
    use ratatui::{
        Terminal,
        backend::TestBackend,
        layout::{Position, Rect},
    };

    #[test]
    fn leave_review_confirmation_uses_a_contextual_title_and_centers_the_message() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| draw_leave_review_confirm(frame, &app))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let row_text = |y| {
            (0..buffer.area.width).fold(String::new(), |mut row, x| {
                if let Some(cell) = buffer.cell((x, y)) {
                    row.push_str(cell.symbol());
                }
                row
            })
        };
        let title_row = (0..buffer.area.height).find(|&y| {
            let row = row_text(y);
            row.contains("╭") && row.contains("Leave review")
        });
        let title_row = title_row.expect("confirmation should name the action in its title");

        assert!(
            row_text(title_row + 2).contains("Leave review mode?"),
            "the confirmation message should sit in the center of the popup"
        );
    }

    #[test]
    fn close_confirm_names_the_branch_and_grows_to_fit() {
        let (width, height, branch) = close_confirm_layout("sixeight/close-pr");
        assert_eq!(branch.as_deref(), Some("sixeight/close-pr"));
        assert_eq!(height, 6);
        assert_eq!(width, CLOSE_CONFIRM_MIN_WIDTH);

        let long = "sixeight/".to_string() + &"a".repeat(80);
        let (width, _, branch) = close_confirm_layout(&long);
        let branch = branch.unwrap();
        assert_eq!(width, CLOSE_CONFIRM_MAX_WIDTH);
        assert!(branch.ends_with('…'));
        assert_eq!(
            branch.chars().count(),
            usize::from(CLOSE_CONFIRM_MAX_WIDTH - 4)
        );
    }

    #[test]
    fn close_confirm_falls_back_when_the_branch_is_unknown() {
        let (width, height, branch) = close_confirm_layout("");
        assert_eq!(branch, None);
        assert_eq!((width, height), (CLOSE_CONFIRM_MIN_WIDTH, 5));
    }

    /// Columns the branch line actually gets: the popup is a bordered block,
    /// so one column goes on each side.
    fn close_confirm_inner_width(width: u16) -> usize {
        usize::from(width.saturating_sub(2))
    }

    #[test]
    fn close_confirm_truncates_exactly_at_the_width_it_can_show() {
        let budget = usize::from(CLOSE_CONFIRM_MAX_WIDTH - 4);

        // One under, exactly at, and one over the budget: the boundary is
        // where an off-by-one either clips a branch that fits or lets an
        // oversized one through.
        let (width, _, branch) = close_confirm_layout(&"a".repeat(budget - 1));
        let branch = branch.unwrap();
        assert!(!branch.contains('…'));
        assert_eq!(branch.chars().count(), budget - 1);
        assert_eq!(width, CLOSE_CONFIRM_MAX_WIDTH - 1);

        let (width, _, branch) = close_confirm_layout(&"a".repeat(budget));
        let branch = branch.unwrap();
        assert!(!branch.contains('…'), "a branch that fits must stay whole");
        assert_eq!(branch.chars().count(), budget);
        assert_eq!(width, CLOSE_CONFIRM_MAX_WIDTH);

        let (width, _, branch) = close_confirm_layout(&"a".repeat(budget + 1));
        let branch = branch.unwrap();
        assert!(branch.ends_with('…'));
        assert_eq!(branch.chars().count(), budget);
        assert_eq!(width, CLOSE_CONFIRM_MAX_WIDTH);
    }

    #[test]
    fn close_confirm_never_goes_below_its_minimum_width() {
        for len in [1, 2, 10, 27, 28, 29] {
            let (width, height, branch) = close_confirm_layout(&"a".repeat(len));
            assert!(
                width >= CLOSE_CONFIRM_MIN_WIDTH,
                "{len}: popup shrank to {width}"
            );
            assert_eq!(height, 6);
            assert_eq!(branch.unwrap().chars().count(), len);
        }
    }

    #[test]
    fn close_confirm_shows_every_branch_it_chose_to_keep() {
        use unicode_width::UnicodeWidthStr;

        // Whatever the layout decided not to cut has to be visible: the branch
        // name is the only thing distinguishing this confirm from the one that
        // closes a different PR, and the deletion is not undoable. Both the
        // sizing and the truncation count characters, but a terminal spends
        // columns, so a wide branch overflows whether or not it was shortened.
        for branch in [
            "sixeight/close-pr",
            "fix/🚀-rocket-launch",
            "feat/日本語ブランチ",
            "リファクタリング/巨大なブランチ名をどこまで表示できるか",
            &"機能".repeat(60),
        ] {
            let (width, _, shown) = close_confirm_layout(branch);
            let shown = shown.unwrap();
            assert!(
                shown.width() <= close_confirm_inner_width(width),
                "{branch:?}: the popup shows {} columns of a name that needs {}",
                close_confirm_inner_width(width),
                shown.width()
            );
        }
    }

    #[test]
    fn close_confirm_does_not_split_a_character_when_it_truncates() {
        // Slicing by byte would either panic or emit a broken code point.
        let long = "🚀".repeat(80);
        let (_, _, shown) = close_confirm_layout(&long);
        let shown = shown.unwrap();

        assert!(shown.ends_with('…'));
        assert!(!shown.contains('\u{fffd}'));
        assert!(shown.chars().all(|c| c == '🚀' || c == '…'));
    }

    #[test]
    fn close_confirm_is_wide_enough_for_its_own_prompt_and_footer() {
        use unicode_width::UnicodeWidthStr;

        // The footer is the only place the cancel key is written and the prompt
        // is what says a branch is about to go, so neither may be squeezed out
        // by the minimum width. The footer's outer padding is decoration and is
        // allowed to be eaten by the border corners.
        let help = popup_help(&[("Enter/y", "confirm"), ("Esc/n", "cancel")]);
        for branch in ["", "topic", "sixeight/close-pr"] {
            let (width, _, named) = close_confirm_layout(branch);
            let inner = close_confirm_inner_width(width);
            let prompt = if named.is_some() {
                "Close PR and delete branch?"
            } else {
                "Close PR?"
            };
            assert!(
                prompt.width() <= inner,
                "{branch:?}: prompt needs {} columns but the popup offers {inner}",
                prompt.width()
            );
            assert!(
                help.trim().width() <= inner,
                "{branch:?}: footer needs {} columns but the popup offers {inner}",
                help.trim().width()
            );
        }
    }

    fn make_annotation(
        check_name: &str,
        level: AnnotationLevel,
        path: &str,
        line: u64,
    ) -> CiAnnotation {
        CiAnnotation {
            path: path.to_string(),
            start_line: line,
            end_line: line,
            level,
            message: format!("error at {path}:{line}"),
            title: String::new(),
            check_name: check_name.to_string(),
        }
    }

    fn make_check_run(
        state: crate::types::ChecksState,
        started_at: Option<&str>,
        completed_at: Option<&str>,
    ) -> crate::types::CheckRun {
        crate::types::CheckRun {
            name: "ci".into(),
            state,
            status: String::new(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: started_at.map(str::to_string),
            completed_at: completed_at.map(str::to_string),
            output_summary: String::new(),
        }
    }

    #[test]
    fn ci_elapsed_duration_advances_then_stops_at_completion() {
        use crate::types::ChecksState;
        let mut run = make_check_run(ChecksState::Pending, Some("2026-07-21T10:00:00Z"), None);
        let now =
            crate::github::client::parse_github_timestamp_unix_seconds("2026-07-21T10:02:15Z")
                .unwrap();
        assert_eq!(ci_run_duration(&run, now), "2m 15s (running)");
        assert_eq!(ci_run_duration(&run, now + 1), "2m 16s (running)");
        assert_eq!(ci_run_duration(&run, now - 200), "0s (running)");
        run.state = ChecksState::Success;
        run.completed_at = Some("2026-07-21T10:02:00Z".into());
        assert_eq!(ci_run_duration(&run, now), "2m");
        assert_eq!(ci_run_duration(&run, now + 3600), "2m");
    }

    #[test]
    fn ci_elapsed_duration_requires_a_valid_start_and_pending_state() {
        use crate::types::ChecksState;
        for run in [
            make_check_run(ChecksState::Pending, None, None),
            make_check_run(ChecksState::Pending, Some("invalid"), None),
            make_check_run(ChecksState::Success, Some("2026-07-21T10:00:00Z"), None),
        ] {
            assert_eq!(ci_run_duration(&run, 0), "-");
        }
    }

    #[test]
    fn ci_elapsed_time_is_shown_in_both_summary_and_detail() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let run = make_check_run(
            crate::types::ChecksState::Pending,
            Some("2099-07-21T10:00:00Z"),
            None,
        );
        assert!(line_text(&ci_run_summary_line(&run, true)).contains("0s (running)"));
        let detail = ci_detail_lines(&run, &[], 80, &app);
        assert!(line_text(&detail[0]).contains("0s (running)"));
    }

    #[test]
    fn ci_popup_distinguishes_waiting_check_from_running_check() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let mut waiting = make_check_run(
            crate::types::ChecksState::Pending,
            Some("2099-07-21T10:00:00Z"),
            None,
        );
        waiting.name = "deploy".into();
        waiting.status = "WAITING".into();

        let summary = ci_run_summary_line(&waiting, false);
        assert_eq!(summary.spans[1].content.as_ref(), "‖ ");
        assert_eq!(summary.spans[1].style.fg, Some(crate::ui::theme::blue()));
        assert!(!line_text(&summary).contains("(running)"));

        let detail = ci_detail_lines(&waiting, &[], 80, &app);
        assert_eq!(detail[0].spans[0].content.as_ref(), "‖ ");
        assert_eq!(detail[0].spans[0].style.fg, Some(crate::ui::theme::blue()));
        assert!(line_text(&detail[0]).contains("waiting"));
        assert!(!line_text(&detail[0]).contains("(running)"));
        assert!(!line_text(&detail[1]).contains("running"));
    }

    #[test]
    fn ci_completion_duration_spans_first_start_to_last_completion() {
        use crate::types::ChecksState;

        let runs = vec![
            make_check_run(
                ChecksState::Success,
                Some("2026-07-21T10:02:00Z"),
                Some("2026-07-21T10:05:00Z"),
            ),
            make_check_run(
                ChecksState::Failure,
                Some("2026-07-21T10:00:00Z"),
                Some("2026-07-21T10:07:00Z"),
            ),
        ];

        assert_eq!(ci_completion_duration(&runs).as_deref(), Some("7m"));
    }

    #[test]
    fn ci_completion_duration_uses_state_and_timestamps_to_detect_completion() {
        use crate::types::ChecksState;

        let running = vec![make_check_run(
            ChecksState::Pending,
            Some("2026-07-21T10:00:00Z"),
            Some("2026-07-21T10:01:00Z"),
        )];
        let missing_timestamps = vec![make_check_run(ChecksState::Success, None, None)];
        let completed_unknown = vec![make_check_run(
            ChecksState::Unknown,
            Some("2026-07-21T10:00:00Z"),
            Some("2026-07-21T10:01:00Z"),
        )];

        assert_eq!(ci_completion_duration(&running), None);
        assert_eq!(ci_completion_duration(&missing_timestamps), None);
        assert_eq!(
            ci_completion_duration(&completed_unknown).as_deref(),
            Some("1m")
        );
    }

    #[test]
    fn ci_popup_title_includes_duration_only_after_all_checks_complete() {
        use crate::types::ChecksState;

        let completed = vec![
            make_check_run(
                ChecksState::Success,
                Some("2026-07-21T10:00:00Z"),
                Some("2026-07-21T10:01:00Z"),
            ),
            make_check_run(
                ChecksState::Failure,
                Some("2026-07-21T10:00:00Z"),
                Some("2026-07-21T10:02:00Z"),
            ),
        ];
        let pending = vec![make_check_run(
            ChecksState::Pending,
            Some("2026-07-21T10:00:00Z"),
            None,
        )];

        assert_eq!(ci_popup_title(&completed), " CI Checks (1/2 passed · 2m) ");
        assert_eq!(ci_popup_title(&pending), " CI Checks (0/1 passed) ");
    }

    #[test]
    fn test_annotations_for_check_filters_by_name() {
        let mut map = CiAnnotationMap::new();
        map.insert(
            "src/main.rs".to_string(),
            vec![
                make_annotation("build", AnnotationLevel::Failure, "src/main.rs", 10),
                make_annotation("lint", AnnotationLevel::Warning, "src/main.rs", 20),
            ],
        );
        map.insert(
            "src/lib.rs".to_string(),
            vec![make_annotation(
                "build",
                AnnotationLevel::Warning,
                "src/lib.rs",
                5,
            )],
        );

        let result = annotations_for_check(&map, "build");
        assert_eq!(result.len(), 2);
        assert!(result.iter().all(|a| a.check_name == "build"));
    }

    #[test]
    fn test_annotations_sorted_by_severity() {
        let mut map = CiAnnotationMap::new();
        map.insert(
            "a.rs".to_string(),
            vec![
                make_annotation("ci", AnnotationLevel::Notice, "a.rs", 1),
                make_annotation("ci", AnnotationLevel::Failure, "a.rs", 2),
                make_annotation("ci", AnnotationLevel::Warning, "a.rs", 3),
            ],
        );

        let result = annotations_for_check(&map, "ci");
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].level, AnnotationLevel::Failure);
        assert_eq!(result[1].level, AnnotationLevel::Warning);
        assert_eq!(result[2].level, AnnotationLevel::Notice);
    }

    #[test]
    fn test_annotations_for_check_empty_when_no_match() {
        let mut map = CiAnnotationMap::new();
        map.insert(
            "a.rs".to_string(),
            vec![make_annotation(
                "build",
                AnnotationLevel::Failure,
                "a.rs",
                1,
            )],
        );

        let result = annotations_for_check(&map, "nonexistent");
        assert!(result.is_empty());
    }

    #[test]
    fn ci_detail_keeps_multiline_summary_and_annotation_messages() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let run = crate::types::CheckRun {
            name: "build-and-test".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: "https://example.com/check".into(),
            conclusion: "FAILURE".into(),
            started_at: Some("2026-07-21T10:00:00Z".into()),
            completed_at: Some("2026-07-21T10:02:00Z".into()),
            output_summary: "summary first\nsummary last".into(),
        };
        let annotation = CiAnnotation {
            path: "src/deep/module.rs".into(),
            start_line: 12,
            end_line: 14,
            level: AnnotationLevel::Failure,
            message: "message first\nmessage last".into(),
            title: "Compile error".into(),
            check_name: run.name.clone(),
        };

        let lines = ci_detail_lines(&run, &[&annotation], 50, &app);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");

        assert!(text.contains("summary last"));
        assert!(text.contains("src/deep/module.rs:12-14"));
        assert!(text.contains("message last"));
    }

    #[test]
    fn ci_detail_includes_the_cached_full_log() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let run = crate::types::CheckRun {
            name: "test".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: "https://github.com/o/r/actions/runs/123/job/456".into(),
            conclusion: "FAILURE".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        };
        app.cache_ci_log(
            run.details_url.clone(),
            crate::app::CiLogState::Loaded(std::sync::Arc::new(
                "2026-07-21T20:21:47Z first command\n2026-07-21T20:21:51Z last command".into(),
            )),
        );

        let lines = ci_detail_lines(&run, &[], 50, &app);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");

        assert!(text.contains("Logs"));
        assert!(text.contains("20:21:51"));
        assert!(text.contains("last command"));
        assert!(!text.contains("2026-07-21T"));
    }

    #[test]
    fn ci_detail_shows_logs_after_annotations_before_fetching() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let run = crate::types::CheckRun {
            name: "test".into(),
            state: crate::types::ChecksState::Failure,
            status: String::new(),
            details_url: "https://github.com/o/r/actions/runs/123/job/456".into(),
            conclusion: "FAILURE".into(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        };

        let lines = ci_detail_lines(&run, &[], 50, &app);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");

        assert!(text.find("Annotations").unwrap() < text.find("Logs").unwrap());
        assert!(text.contains("Press L to fetch logs"));
    }

    #[test]
    fn symbol_outline_metadata_hugs_the_right_edge_and_aligns_across_rows() {
        let mut app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let diff_files = vec![
            crate::types::DiffFile::from_patch(
                "web/app/portal-web/src/app/(private)/(catalog)/items/detail/_components/ItemCategoryMembershipSection.tsx",
                "@@ -1,1 +1,2 @@\n context\n+type X = 1;\n",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "web/app/portal-web/src/app/(private)/(catalog)/items/detail/page.stories.ts",
                "@@ -1,1 +1,2 @@\n context\n+type X = 1;\n",
                "modified",
            ),
        ];
        let items = vec![
            crate::definition::SymbolOutline {
                file_index: 0,
                diff_idx: 1,
                new_line: 15,
                kind: "type",
                name: "ItemCategoryAssignmentOptionsQuery".to_string(),
                signature: "type ItemCategoryAssignmentOptionsQuery,".to_string(),
                fan_in: 0,
            },
            crate::definition::SymbolOutline {
                file_index: 0,
                diff_idx: 2,
                new_line: 138,
                kind: "const",
                name: "pathname".to_string(),
                signature: "const pathname = usePathname();".to_string(),
                fan_in: 13,
            },
            // Signature contains wide (double-column) Japanese characters -
            // this is the row most likely to reveal a display-width miscount.
            crate::definition::SymbolOutline {
                file_index: 1,
                diff_idx: 3,
                new_line: 177,
                kind: "const",
                name: "categorySection".to_string(),
                signature:
                    "const categorySection = page.getByRole(\"region\", { name: \"カテゴリ一覧\" });"
                        .to_string(),
                fan_in: 5,
            },
            crate::definition::SymbolOutline {
                file_index: 1,
                diff_idx: 4,
                new_line: 1469,
                kind: "call",
                name: "buildDetailPath".to_string(),
                signature: "buildDetailPath(\"/catalog/items/detail\", {"
                    .to_string(),
                fan_in: 0,
            },
        ];
        app.set_symbol_outline_for_test(diff_files, items);

        let backend = TestBackend::new(220, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_symbol_outline(frame, &app))
            .unwrap();
        let buf = terminal.backend().buffer().clone();

        let find_col = |y: u16, needle: &str| -> Option<u16> {
            let chars: Vec<char> = needle.chars().collect();
            (0..buf.area.width.saturating_sub(chars.len() as u16)).find(|&x| {
                chars.iter().enumerate().all(|(i, &c)| {
                    buf.cell((x + i as u16, y))
                        .map(|cell| cell.symbol() == c.to_string())
                        .unwrap_or(false)
                })
            })
        };
        let col_of = |needle: &str| -> u16 {
            (0..buf.area.height)
                .find_map(|y| find_col(y, needle))
                .unwrap_or_else(|| panic!("{needle:?} not found in rendered popup"))
        };

        let line_cols = ["L15", "L138", "L177", "L1469"].map(col_of);
        assert!(
            line_cols.windows(2).all(|w| w[0] == w[1]),
            "line-number column drifted: {:?}",
            ["L15", "L138", "L177", "L1469"].into_iter().zip(line_cols)
        );

        let refs_cols = ["refs 13", "refs 5"].map(col_of);
        assert_eq!(
            refs_cols[0], refs_cols[1],
            "refs column drifted when a signature has wide characters"
        );

        // The file header is long enough to force the popup wider than any
        // signature needs - exactly the case where the metadata used to be
        // stranded mid-row instead of hugging the right edge like the
        // header's own "N symbols" label does.
        let last_nonspace_col = |y: u16| -> u16 {
            (0..buf.area.width)
                .rev()
                .find(|&x| {
                    buf.cell((x, y))
                        .map(|cell| !cell.symbol().trim().is_empty())
                        .unwrap_or(false)
                })
                .expect("row has no visible content")
        };
        let header_row_y = (0..buf.area.height)
            .find(|&y| find_col(y, "ItemCategoryMembershipSection").is_some())
            .expect("file header row not found");
        // "L1469" is the widest line number in this fixture, so its field has
        // no trailing pad - its own last character is the row's right edge.
        let widest_line_row_y = (0..buf.area.height)
            .find(|&y| find_col(y, "L1469").is_some())
            .expect("L1469 row not found");
        assert_eq!(
            last_nonspace_col(header_row_y),
            last_nonspace_col(widest_line_row_y),
            "refs/line metadata should hug the same right edge as the file header"
        );
    }

    fn line_text(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|s| s.content.to_string())
            .collect::<Vec<_>>()
            .join("")
    }

    #[test]
    fn url_selector_labels_align_to_column_width() {
        for label in ["PR page", "Linear URL", "Claude Code"] {
            let (visible_label, padding) = url_selector_label_cell(label, 11);
            assert_eq!(
                super::super::helpers::display_width(&visible_label) + padding,
                11,
                "the separator after {label:?} should be in the same column"
            );
        }
    }

    #[test]
    fn url_selector_gives_unlabeled_urls_a_column_label() {
        let url = "https://app.notion.com/p/00000000000000000000000000000000";
        let item = crate::app::UrlSelectorItem {
            label: url.into(),
            display_value: url.into(),
            action: crate::app::UrlSelectorAction::OpenUrl(url.into()),
        };

        assert_eq!(url_selector_display_label(&item), "URL");
    }

    #[test]
    fn url_selector_popup_width_tracks_content_with_a_terminal_limit() {
        assert_eq!(url_selector_popup_width(100, 60, 44, 16), 64);
        assert_eq!(url_selector_popup_width(100, 20, 44, 16), 46);
        assert_eq!(url_selector_popup_width(100, 50, 44, 16), 54);
        assert_eq!(url_selector_popup_width(60, 100, 44, 16), 58);
    }

    #[test]
    fn url_selector_body_area_keeps_cursor_space_left_and_padding_right() {
        assert_eq!(
            url_selector_body_area(Rect::new(10, 20, 60, 5)),
            Rect::new(10, 20, 58, 5)
        );
        assert_eq!(
            url_selector_body_area(Rect::new(10, 20, 3, 5)),
            Rect::new(10, 20, 1, 5)
        );
    }

    #[test]
    fn commit_selector_shows_commit_author() {
        let commit = crate::types::PrCommit {
            sha: "abcdef123456".into(),
            short_sha: "abcdef1".into(),
            message_headline: "Fix the parser".into(),
            author: "Alice Example".into(),
            committed_at: "2026-08-26T12:34:56Z".into(),
        };
        let line = commit_selector_line(
            &commit,
            "  ",
            "",
            &[],
            96,
            Style::default(),
            dim_style(),
            false,
        );
        let text = line_text(&line);
        assert!(
            text.contains("Alice Example"),
            "commit author should be visible: {text}"
        );

        let narrow = commit_selector_line(
            &commit,
            "  ",
            " (current)",
            &[],
            40,
            Style::default(),
            dim_style(),
            false,
        );
        let narrow_text = line_text(&narrow);
        assert!(
            super::super::helpers::display_width(&narrow_text) <= 40,
            "narrow commit row exceeds its budget: {narrow_text:?}"
        );
    }

    #[test]
    fn commit_selector_line_shows_review_badges_and_fits_width() {
        let commit = crate::types::PrCommit {
            sha: "abcdef123456".into(),
            short_sha: "abcdef1".into(),
            message_headline: "Fix the parser".into(),
            author: "Alice".into(),
            committed_at: "2026-08-26T12:34:56Z".into(),
        };
        let badges = vec![
            crate::app::CommitReviewBadge {
                author: "bob".into(),
                state: crate::types::ReviewerState::Dismissed,
            },
            crate::app::CommitReviewBadge {
                author: "carol".into(),
                state: crate::types::ReviewerState::Approved,
            },
        ];

        let wide = commit_selector_line(
            &commit,
            "  ",
            "",
            &badges,
            100,
            Style::default(),
            dim_style(),
            false,
        );
        let wide_text = line_text(&wide);
        assert!(
            wide_text.contains("− @bob") && wide_text.contains("✓ @carol"),
            "review badges should be rendered on commit row: {wide_text}"
        );
        assert!(
            super::super::helpers::display_width(&wide_text) <= 100,
            "wide commit row exceeds budget: {wide_text:?}"
        );

        let narrow = commit_selector_line(
            &commit,
            "  ",
            " (current)",
            &badges,
            44,
            Style::default(),
            dim_style(),
            true,
        );
        let narrow_text = line_text(&narrow);
        assert!(
            super::super::helpers::display_width(&narrow_text) <= 44,
            "narrow commit row with badges exceeds budget: {narrow_text:?}"
        );
    }

    fn render_text_input_rows(
        text: &str,
        cursor: (usize, usize),
        area: Rect,
    ) -> (Vec<String>, Position) {
        let backend = TestBackend::new(area.width, area.height);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal
            .draw(|frame| render_text_input(text, cursor, area, frame, true))
            .unwrap();

        let rows = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| {
                        terminal
                            .backend()
                            .buffer()
                            .cell((x, y))
                            .unwrap()
                            .symbol()
                            .to_string()
                    })
                    .collect::<String>()
            })
            .collect();
        let cursor = terminal.get_cursor_position().unwrap();

        (rows, cursor)
    }

    #[test]
    fn discussion_panes_use_side_by_side_layout_when_space_allows() {
        let inner = Rect::new(2, 3, 100, 24);

        let panes = discussion_panes(inner);

        assert_eq!(panes.list, Some(Rect::new(2, 3, 34, 24)));
        assert_eq!(panes.detail, Rect::new(37, 3, 65, 24));
    }

    #[test]
    fn selected_thread_summary_uses_neutral_text_with_a_selection_background() {
        let style = comment_thread_summary_style(true, false);

        assert_eq!(style.fg, normal_style().fg);
        assert_eq!(style.bg, Some(cursor_bg()));
        assert!(style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn discussion_panel_border_distinguishes_focus() {
        let focused = discussion_panel_border_style(true);
        let inactive = discussion_panel_border_style(false);

        assert_eq!(focused.fg, Some(crate::ui::theme::cyan()));
        assert!(focused.add_modifier.contains(Modifier::BOLD));
        assert_eq!(inactive.fg, Some(crate::ui::theme::border()));
    }

    #[test]
    fn discussion_panes_stack_list_above_detail_on_narrow_terminals() {
        let inner = Rect::new(2, 3, 70, 16);

        let panes = discussion_panes(inner);

        assert_eq!(panes.list, Some(Rect::new(2, 3, 70, 5)));
        assert_eq!(panes.detail, Rect::new(2, 8, 70, 11));
    }

    #[test]
    fn detail_viewport_height_matches_stacked_popup_layout() {
        assert_eq!(
            discussion_detail_viewport_height(Rect::new(0, 0, 80, 24)),
            7
        );
    }

    #[test]
    fn detail_viewport_height_matches_side_by_side_popup_layout() {
        assert_eq!(
            discussion_detail_viewport_height(Rect::new(0, 0, 120, 40)),
            24
        );
    }

    #[test]
    fn detail_window_clamps_scroll_and_fills_the_viewport() {
        let lines: Vec<Line<'static>> = (0..10).map(|i| Line::from(format!("line {i}"))).collect();

        let visible = detail_window(&lines, 4, 99);

        assert_eq!(visible.len(), 4);
        assert_eq!(line_text(&visible[0]), "line 6");
        assert_eq!(line_text(&visible[3]), "line 9");
    }

    #[test]
    fn pr_comment_detail_renders_wrapped_markdown_and_expands_emoji() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let comment = crate::types::PrComment {
            is_minimized: false,
            id: None,
            node_id: String::new(),
            html_url: String::new(),
            author: "ku".into(),
            body: "LGTM :octocat:\n\nThis is a very long review comment that should wrap across multiple lines when selected so the full body remains readable.".into(),
            created_at: "2026-08-04T06:48:00Z".into(),
            updated_at: String::new(),
            comment_type: crate::types::PrCommentType::ReviewSummary("APPROVED".into()),
            review_id: Some(1),
            commit_id: None,
            reactions: Default::default(),
        };

        let summary = line_text(&pr_comment_summary_line(&comment, false));
        assert!(
            summary.contains("✓ ") && summary.contains("Approved") && summary.contains("LGTM 🐙"),
            "summary should show icon, kind, and expanded emoji: {summary}"
        );
        assert!(!summary.contains(":octocat:"), "{summary}");

        let lines = pr_comment_detail_lines(&comment, 40, &app);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(lines.len() > 3, "long body should wrap: {text}");
        assert!(text.contains("Review · approved"), "{text}");
        assert!(text.contains("LGTM 🐙"), "emoji should be expanded: {text}");
        assert!(!text.contains(":octocat:"), "{text}");
    }

    #[test]
    fn pr_comment_shows_commit_sha_in_summary_and_detail() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let comment = crate::types::PrComment {
            is_minimized: false,
            id: None,
            node_id: String::new(),
            html_url: String::new(),
            author: "bob".into(),
            body: String::new(),
            created_at: "2026-08-04T06:48:00Z".into(),
            updated_at: String::new(),
            comment_type: crate::types::PrCommentType::ReviewSummary("DISMISSED".into()),
            review_id: Some(2),
            commit_id: Some("abcdef1234567890".into()),
            reactions: Default::default(),
        };

        let summary = line_text(&pr_comment_summary_line(&comment, false));
        assert!(
            summary.contains("Dismissed") && summary.contains("at abcdef1"),
            "empty review summary should show commit sha: {summary}"
        );

        let lines = pr_comment_detail_lines(&comment, 60, &app);
        let header = line_text(&lines[0]);
        assert!(
            header.contains("Review · dismissed") && header.contains("at abcdef1"),
            "detail header should show commit sha: {header}"
        );
    }

    #[test]
    fn pr_comment_detail_keeps_full_body_and_shows_images() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let body = (1..=40)
            .map(|i| format!("paragraph {i} with enough text to wrap"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let comment = crate::types::PrComment {
            is_minimized: false,
            id: Some(1),
            node_id: String::new(),
            html_url: String::new(),
            author: "bob".into(),
            body,
            created_at: "2026-07-12T00:00:00Z".into(),
            updated_at: String::new(),
            comment_type: crate::types::PrCommentType::IssueComment,
            review_id: None,
            commit_id: None,
            reactions: Default::default(),
        };
        let lines = pr_comment_detail_lines(&comment, 40, &app);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(
            text.contains("paragraph 40"),
            "detail should keep the full body for independent scrolling: {text}"
        );

        let image_comment = crate::types::PrComment {
            body: "![screenshot](https://example.com/screenshot.png)".into(),
            ..comment
        };
        let image_lines = pr_comment_detail_lines(&image_comment, 80, &app);
        let image_text = image_lines
            .iter()
            .map(line_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            image_text.contains("🖼  screenshot"),
            "image should get a slot: {image_text}"
        );
    }

    #[test]
    fn thread_detail_shows_images_in_comment_body() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let thread = crate::types::CommentThread {
            node_id: "t1".into(),
            path: "src/app.rs".into(),
            line: Some(42),
            original_line: None,
            side: "RIGHT".into(),
            comments: vec![crate::types::ReviewComment {
                is_minimized: false,
                id: 10,
                node_id: "c1".into(),
                html_url: String::new(),
                review_id: Some(1),
                author: "alice".into(),
                body: "![screenshot](https://example.com/screenshot.png)".into(),
                created_at: "2026-07-12T00:00:00Z".into(),
                updated_at: String::new(),
                path: "src/app.rs".into(),
                line: Some(42),
                original_line: None,
                side: "RIGHT".into(),
                reactions: Default::default(),
            }],
            is_resolved: false,
            is_outdated: false,
        };

        let lines = comment_thread_detail_lines(&thread, 80, &app);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");

        assert!(
            text.contains("🖼  screenshot"),
            "image should get a slot: {text}"
        );
    }

    #[test]
    fn comment_thread_detail_lines_syntax_highlights_code_snippets() {
        let app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        let url = "https://github.com/o/r/blob/abcdef1/exporter/logs.go#L345-L347";
        app.insert_test_snippet(
            url.to_string(),
            crate::app::SnippetState::Loaded(vec![
                "// override project ID".into(),
                "if found := ok; found {".into(),
                "    projectID = \"demo\"".into(),
            ]),
        );
        let thread = crate::types::CommentThread {
            node_id: "t1".into(),
            path: "config.yaml".into(),
            line: Some(40),
            original_line: None,
            side: "RIGHT".into(),
            comments: vec![crate::types::ReviewComment {
                is_minimized: false,
                id: 10,
                node_id: "c1".into(),
                html_url: String::new(),
                review_id: Some(1),
                author: "alice".into(),
                body: url.into(),
                created_at: "2026-07-12T00:00:00Z".into(),
                updated_at: String::new(),
                path: "config.yaml".into(),
                line: Some(40),
                original_line: None,
                side: "RIGHT".into(),
                reactions: Default::default(),
            }],
            is_resolved: false,
            is_outdated: false,
        };

        let lines = comment_thread_detail_lines(&thread, 80, &app);
        let code_line = lines
            .iter()
            .find(|line| line_text(line).contains("if found := ok; found {"))
            .expect("snippet code line should be rendered");
        let code_fgs: std::collections::HashSet<_> = code_line
            .spans
            .iter()
            .filter(|span| !span.content.trim().is_empty())
            .filter_map(|span| span.style.fg)
            .collect();
        assert!(
            code_fgs.len() > 2,
            "expected syntax-highlighted spans with distinct colors, got spans: {:?}",
            code_line.spans
        );
    }

    #[test]
    fn pr_comment_summary_line_shows_type_icons() {
        let make = |comment_type| crate::types::PrComment {
            is_minimized: false,
            id: Some(1),
            node_id: String::new(),
            html_url: String::new(),
            author: "alice".into(),
            body: "hello".into(),
            created_at: "2026-07-12T00:00:00Z".into(),
            updated_at: String::new(),
            comment_type,
            review_id: Some(1),
            commit_id: None,
            reactions: Default::default(),
        };

        let issue = line_text(&pr_comment_summary_line(
            &make(crate::types::PrCommentType::IssueComment),
            false,
        ));
        assert!(issue.contains("✎ PR"), "{issue}");

        let approved = line_text(&pr_comment_summary_line(
            &make(crate::types::PrCommentType::ReviewSummary(
                "APPROVED".into(),
            )),
            false,
        ));
        assert!(approved.contains("✓ Approved"), "{approved}");

        let changes = line_text(&pr_comment_summary_line(
            &make(crate::types::PrCommentType::ReviewSummary(
                "CHANGES_REQUESTED".into(),
            )),
            false,
        ));
        assert!(changes.contains("✗ Changes"), "{changes}");

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let nerd_comment = pr_comment_type_meta(&crate::types::PrCommentType::IssueComment);
            assert_eq!(nerd_comment.0, "\u{ea6b}");

            let nerd_dismissed = pr_comment_type_meta(&crate::types::PrCommentType::ReviewSummary(
                "DISMISSED".into(),
            ));
            assert_eq!(nerd_dismissed.0, "\u{eacc}");

            let resolved_thread = crate::types::CommentThread {
                node_id: "t1".into(),
                path: "src/lib.rs".into(),
                line: Some(12),
                original_line: Some(12),
                side: "RIGHT".into(),
                is_resolved: true,
                is_outdated: false,
                comments: vec![],
            };
            let resolved_text = line_text(&comment_thread_summary_line(&resolved_thread, false));
            assert!(
                resolved_text.contains("lib.rs:12 \u{eab2}"),
                "{resolved_text}"
            );

            let outdated_thread = crate::types::CommentThread {
                is_resolved: false,
                is_outdated: true,
                ..resolved_thread
            };
            let outdated_text = line_text(&comment_thread_summary_line(&outdated_thread, false));
            assert!(
                outdated_text.contains("lib.rs:12 \u{ea82}"),
                "{outdated_text}"
            );
        });
    }

    #[test]
    fn comment_thread_summary_line_shows_leading_icon_for_active_and_inactive_threads() {
        let active_thread = crate::types::CommentThread {
            node_id: "t1".into(),
            path: "src/index.ts".into(),
            line: Some(106),
            original_line: Some(106),
            side: "RIGHT".into(),
            is_resolved: false,
            is_outdated: false,
            comments: vec![],
        };
        let resolved_thread = crate::types::CommentThread {
            is_resolved: true,
            ..active_thread.clone()
        };
        let outdated_thread = crate::types::CommentThread {
            is_outdated: true,
            ..active_thread.clone()
        };

        let unicode_active = line_text(&comment_thread_summary_line(&active_thread, false));
        assert!(
            unicode_active.contains("● index.ts:106"),
            "{unicode_active}"
        );
        let unicode_resolved = line_text(&comment_thread_summary_line(&resolved_thread, false));
        assert!(
            unicode_resolved.contains("✎ index.ts:106 ✓"),
            "{unicode_resolved}"
        );
        let unicode_outdated = line_text(&comment_thread_summary_line(&outdated_thread, false));
        assert!(
            unicode_outdated.contains("✎ index.ts:106 ◌"),
            "{unicode_outdated}"
        );

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let nerd_active = line_text(&comment_thread_summary_line(&active_thread, false));
            assert!(
                nerd_active.contains("\u{ec0a} index.ts:106"),
                "{nerd_active}"
            );
            let nerd_resolved = line_text(&comment_thread_summary_line(&resolved_thread, false));
            assert!(
                nerd_resolved.contains("\u{ea6b} index.ts:106 \u{eab2}"),
                "{nerd_resolved}"
            );
            let nerd_outdated = line_text(&comment_thread_summary_line(&outdated_thread, false));
            assert!(
                nerd_outdated.contains("\u{ea6b} index.ts:106 \u{ea82}"),
                "{nerd_outdated}"
            );
        });
    }

    #[test]
    fn format_reply_source_lines_truncates_and_adds_ellipsis() {
        let lines = format_reply_source_lines(
            "alice",
            "2025-01-02T03:04:05Z",
            "line 1\nline 2\nline 3\nline 4",
            80,
            3,
        );

        assert_eq!(lines.len(), 3);
        // The stamp renders in the machine's zone; `types::comment` pins the
        // conversion, so the header only has to carry whatever it produces.
        assert_eq!(
            line_text(&lines[0]),
            format!(
                "Original @alice {}",
                crate::types::format_datetime("2025-01-02T03:04:05Z")
            )
        );
        assert_eq!(line_text(&lines[1]), "line 1");
        assert_eq!(line_text(&lines[2]), "line 2…");
    }

    #[test]
    fn comment_list_popup_shows_loading_state_instead_of_zero_while_fetching() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        app.set_review_pr_for_test(crate::types::PullRequest::for_test("o", "r", 1));
        app.set_diff_loading_for_test(true);

        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        terminal
            .draw(|frame| draw_comment_list_popup(frame, &app))
            .unwrap();
        let loading_text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();

        assert!(
            loading_text.contains("Loading comments"),
            "expected loading message while comments are fetching: {loading_text}"
        );
        assert!(
            !loading_text.contains("Comments (0)"),
            "should not show misleading 0 count while loading: {loading_text}"
        );
        assert!(
            !loading_text.contains("No comments"),
            "should not say 'No comments' while loading: {loading_text}"
        );

        app.set_diff_loading_for_test(false);
        terminal
            .draw(|frame| draw_comment_list_popup(frame, &app))
            .unwrap();
        let empty_text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();

        assert!(
            empty_text.contains("Comments (0) · created↑"),
            "should show 0 count and sort indicator once loading finishes with no comments: {empty_text}"
        );
        assert!(
            empty_text.contains("No comments"),
            "should show 'No comments' once loading finishes: {empty_text}"
        );
    }

    #[test]
    fn comment_list_popup_reorders_rendered_rows_on_sort_keys() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            owner: "o".into(),
            repo: "r".into(),
            root: std::path::PathBuf::from("/tmp"),
        });
        app.set_review_pr_for_test(crate::types::PullRequest::for_test("o", "r", 1));
        app.set_comment_list_open_for_test(true);
        app.set_pr_comments_for_test(vec![
            crate::types::PrComment {
                is_minimized: false,
                id: Some(1),
                node_id: "IC_1".into(),
                html_url: String::new(),
                author: "alice".into(),
                body: "FIRST_MSG".into(),
                created_at: "2026-07-12T01:00:00Z".into(),
                updated_at: "2026-07-12T09:00:00Z".into(),
                comment_type: crate::types::PrCommentType::IssueComment,
                review_id: None,
                commit_id: None,
                reactions: Default::default(),
            },
            crate::types::PrComment {
                is_minimized: false,
                id: Some(2),
                node_id: "IC_2".into(),
                html_url: String::new(),
                author: "bob".into(),
                body: "SECOND_MSG".into(),
                created_at: "2026-07-12T05:00:00Z".into(),
                updated_at: "2026-07-12T05:00:00Z".into(),
                comment_type: crate::types::PrCommentType::IssueComment,
                review_id: None,
                commit_id: None,
                reactions: Default::default(),
            },
        ]);

        let render_rows = |app: &App| -> Vec<String> {
            let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
            terminal
                .draw(|frame| draw_comment_list_popup(frame, app))
                .unwrap();
            let buf = terminal.backend().buffer();
            (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect()
        };
        let list_row_of = |rows: &[String], needle: &str| -> usize {
            rows.iter()
                .position(|row| row.contains("PR") && row.contains(needle))
                .unwrap_or_else(|| panic!("missing {needle} in rows:\n{}", rows.join("\n")))
        };

        let before = render_rows(&app);
        assert!(list_row_of(&before, "FIRST_MSG") < list_row_of(&before, "SECOND_MSG"));

        // Press Shift+S -> Created Desc flips rendered rows
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT));
        let desc = render_rows(&app);
        assert!(desc[1].contains("created↓") || desc.iter().any(|r| r.contains("created↓")));
        assert!(list_row_of(&desc, "SECOND_MSG") < list_row_of(&desc, "FIRST_MSG"));

        // Press s -> Updated Desc puts FIRST_MSG (updated 09:00) above SECOND_MSG (updated 05:00)
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        let updated_desc = render_rows(&app);
        assert!(updated_desc.iter().any(|r| r.contains("updated↓")));
        assert!(list_row_of(&updated_desc, "FIRST_MSG") < list_row_of(&updated_desc, "SECOND_MSG"));
    }

    #[test]
    fn comment_list_popup_help_keeps_core_shortcuts_only() {
        let help = comment_list_popup_help_line(false);
        assert_eq!(
            help,
            popup_help(&[
                ("j/k", "move"),
                ("Tab", "pane"),
                ("f", "filter"),
                ("s/S", "sort"),
                ("Enter", "jump"),
                ("y", "copy"),
                ("Esc", "close"),
            ])
        );
        assert!(!help.contains("Ctrl-"));
        assert!(!help.contains("gg/G"));
        assert!(!help.contains("reply"));
        assert!(!help.contains("resolve"));
        assert!(!help.contains("minimize"));
    }

    #[test]
    fn ci_popup_help_keeps_core_shortcuts_only() {
        let help = ci_popup_help_line(true, true);
        assert_eq!(
            help,
            popup_help(&[
                ("/", "filter"),
                ("j/k", "move"),
                ("Tab", "pane"),
                ("a/O/c", "fold"),
                ("{/}", "group"),
                ("[/]", "issue"),
                ("o", "open"),
                ("r", "rerun"),
                ("Esc", "close"),
            ])
        );
        assert!(!help.contains("Ctrl-"));
        assert!(!help.contains("gg/G"));
        assert!(!help.contains("logs"));
        assert_eq!(
            ci_popup_help_line(false, false),
            popup_help(&[("Esc", "close")])
        );
    }

    #[test]
    fn comments_and_ci_popup_help_fit_narrow_popups_without_clipping() {
        for width in [40u16, 60, 80] {
            let budget = width.saturating_sub(2) as usize;
            let comments = comment_list_popup_help_line_for_width(width, true, true);
            assert!(
                super::super::helpers::display_width(&comments) <= budget,
                "comments help {comments:?} exceeded budget {budget}"
            );
            assert!(comments.contains("Esc close"), "{comments:?}");

            let ci = ci_popup_help_line_for_width(width, true, true);
            assert!(
                super::super::helpers::display_width(&ci) <= budget,
                "ci help {ci:?} exceeded budget {budget}"
            );
            assert!(ci.contains("Esc close"), "{ci:?}");
        }
    }

    #[test]
    fn merge_popup_strings_hide_the_merge_execution_strategy() {
        let wide = merge_popup_help_line(120, false);
        assert!(wide.contains("merge"));
        assert!(!wide.contains("auto-merge"));
        assert!(wide.contains("snippets/options"));
        assert!(wide.contains("\u{2502}"));

        let stacked = merge_popup_help_line_with_stack(120, false, true);
        assert!(stacked.contains("A-S"));
        assert!(stacked.contains("stack"));
        assert!(!stacked.contains("auto-merge"));
    }

    #[test]
    fn auto_merge_comment_popup_names_the_action() {
        let wide = merge_popup_help_line(120, true);
        assert!(wide.contains("post"));
        assert!(wide.contains("editor"));
    }

    #[test]
    fn merge_popup_accent_switches_to_error_for_other_authors_pr() {
        assert_eq!(merge_popup_accent(false), PopupAccent::Merge);
        assert_eq!(merge_popup_accent(true), PopupAccent::Error);
    }

    #[test]
    fn draw_merge_popup_shows_warning_banner_for_other_authors_pr() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 42);
        pr.is_author = false;
        pr.author = "dependabot[bot]".to_string();
        pr.title = "Bump serde".to_string();
        app.set_pull_requests_for_test(vec![pr]);
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('!'),
            crossterm::event::KeyModifiers::NONE,
        ));

        let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
        terminal
            .draw(|frame| draw_merge_popup(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rendered = (0..20)
            .map(|y| {
                (0..90)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains("Merge · Not your PR"), "{rendered}");
        assert!(rendered.contains("@dependabot[bot]"), "{rendered}");
        assert!(rendered.contains("Bump serde"), "{rendered}");
        assert!(rendered.contains("someone else's PR"), "{rendered}");
    }

    #[test]
    fn render_text_input_wraps_long_lines_and_moves_cursor_to_wrapped_row() {
        let (rows, cursor) = render_text_input_rows("abcdef", (0, 5), Rect::new(0, 0, 4, 3));

        assert_eq!(rows[0], "abcd");
        assert_eq!(rows[1], "ef  ");
        assert_eq!(cursor, Position::new(1, 1));
    }

    #[test]
    fn render_text_input_wraps_wide_characters() {
        let (rows, cursor) = render_text_input_rows("あいう", (0, 2), Rect::new(0, 0, 4, 3));

        assert_eq!(rows[0], "あ い ");
        assert_eq!(rows[1], "う   ");
        assert_eq!(cursor, Position::new(0, 1));
    }

    #[test]
    fn render_text_input_breaks_english_text_at_spaces() {
        let (rows, _) =
            render_text_input_rows("the quick brown fox", (0, 0), Rect::new(0, 0, 8, 4));

        assert_eq!(rows[0], "the     ");
        assert_eq!(rows[1], "quick   ");
        assert_eq!(rows[2], "brown   ");
        assert_eq!(rows[3], "fox     ");
    }

    /// More wrapped rows than the area is tall: the view scrolls so the caret
    /// stays on screen instead of the caret walking off the bottom.
    #[test]
    fn render_text_input_keeps_the_cursor_visible_when_wrapped_rows_overflow() {
        let (rows, cursor) =
            render_text_input_rows("aaaa bbbb cccc dddd", (0, 19), Rect::new(0, 0, 5, 2));

        assert_eq!(rows[1], "dddd ");
        assert_eq!(cursor, Position::new(4, 1));
    }

    /// The help sits on the bottom border and is truncated in silence, so it has
    /// to fit whole at every width — including the narrow ones, where
    /// `large_popup_size` clamps the popup to `area.width - 4`.
    #[test]
    fn popup_help_lines_for_text_inputs_fit_every_popup_width() {
        for popup_w in [36u16, 50, 64, 80, 120] {
            let budget = popup_w.saturating_sub(2) as usize;
            for line in [
                comment_popup_help_line(false, popup_w, CommentDeliveryMode::PostImmediately),
                comment_popup_help_line(false, popup_w, CommentDeliveryMode::AddToPendingReview),
                comment_popup_help_line(false, popup_w, CommentDeliveryMode::CopyPrompt),
                comment_popup_help_line(true, popup_w, CommentDeliveryMode::PostImmediately),
                submit_popup_help_line(popup_w),
                merge_popup_help_line(popup_w, false),
                merge_popup_help_line_with_stack(popup_w, false, true),
            ] {
                assert!(
                    super::super::helpers::display_width(&line) <= budget,
                    "help line {line:?} is cut off at popup width {popup_w}"
                );
            }
        }
    }

    #[test]
    fn comment_popup_title_and_help_reflect_delivery_mode() {
        let line_target = CommentTarget::Line {
            path: "src/main.rs".into(),
            line: 12,
            side: "RIGHT".into(),
            start_line: None,
            start_side: None,
        };
        let pr_target = CommentTarget::PrLevel;

        let live_mode = comment_delivery_mode(false, false, &line_target);
        assert_eq!(live_mode, CommentDeliveryMode::PostImmediately);
        assert!(comment_popup_title(live_mode, "main.rs:12(R)").contains("posts now"));
        assert!(comment_popup_help_line(false, 120, live_mode).contains("Enter post"));

        let pending_mode = comment_delivery_mode(false, true, &line_target);
        assert_eq!(pending_mode, CommentDeliveryMode::AddToPendingReview);
        assert!(comment_popup_title(pending_mode, "main.rs:12(R)").contains("Pending Review"));
        assert!(comment_popup_help_line(false, 120, pending_mode).contains("Enter add"));

        // PR-level comments always post immediately even while reviewing.
        let pr_while_reviewing = comment_delivery_mode(false, true, &pr_target);
        assert_eq!(pr_while_reviewing, CommentDeliveryMode::PostImmediately);

        let local_copy = comment_delivery_mode(true, false, &line_target);
        assert_eq!(local_copy, CommentDeliveryMode::CopyPrompt);
        assert!(comment_popup_title(local_copy, "main.rs:12(R)").contains("Copy Prompt"));
        assert!(comment_popup_help_line(false, 120, local_copy).contains("Enter copy"));
    }

    /// Tab is how the merge method and the review event are reached, so it
    /// outranks the hints that shortening drops first.
    #[test]
    fn popup_help_lines_keep_the_tab_hint_at_a_common_terminal_width() {
        let popup_w = large_popup_size(Rect::new(0, 0, 80, 24)).0;

        assert!(submit_popup_help_line(popup_w).contains("Tab"));
        assert!(merge_popup_help_line(popup_w, false).contains("Tab"));
        assert!(merge_popup_help_line_with_stack(popup_w, false, true).contains("Tab"));
    }

    #[test]
    fn popup_help_lines_for_text_inputs_name_the_newline_key() {
        for line in [
            comment_popup_help_line(false, 120, CommentDeliveryMode::PostImmediately),
            submit_popup_help_line(120),
            merge_popup_help_line(120, false),
            merge_popup_help_line_with_stack(120, false, true),
        ] {
            assert!(line.contains("newline"), "help line {line:?} hides newline");
        }
    }

    #[test]
    fn comment_popup_grows_with_the_wrapped_input_but_never_shrinks_below_the_old_size() {
        let area = Rect::new(0, 0, 100, 40);

        assert_eq!(comment_popup_height(area, 10, false, false), 12);
        assert_eq!(comment_popup_height(area, 20, false, false), 22);
        assert_eq!(comment_popup_height(area, 10, true, false), 19);
        assert_eq!(comment_popup_height(area, 100, false, false), 36);
    }

    /// The deliberate half of the trade: a draft that has grown past the reserve
    /// does give rows back while the dropdown is open, and takes them straight
    /// back when it closes.
    #[test]
    fn a_long_draft_yields_rows_to_the_mention_dropdown() {
        let area = Rect::new(0, 0, 100, 40);

        assert_eq!(comment_popup_height(area, 40, false, false), 36);
        assert_eq!(comment_popup_height(area, 40, false, true), 26);
    }

    /// The dropdown hangs below the popup and is dropped without a word when it
    /// does not fit, so a grown popup must not push it off screen.
    #[test]
    fn comment_popup_leaves_room_for_the_mention_dropdown() {
        let area = Rect::new(0, 0, 100, 40);

        let popup_h = comment_popup_height(area, 100, false, true);
        let popup_y = (area.height - popup_h) / 2;

        assert!(
            popup_y + popup_h + MENTION_POPUP_MAX_H <= area.height,
            "popup of {popup_h} rows at y={popup_y} hides the mention dropdown"
        );
    }

    /// Holding room back for the dropdown must never eat into the input itself:
    /// on a short terminal there is nothing to hold back, and a popup squeezed
    /// below its floor would hide the text being typed.
    #[test]
    fn opening_the_mention_dropdown_does_not_shrink_the_comment_input() {
        for height in [16u16, 20, 24, 40] {
            let area = Rect::new(0, 0, 100, height);

            let quiet = comment_popup_height(area, 10, false, false);
            let mentioning = comment_popup_height(area, 10, false, true);

            assert_eq!(
                mentioning, quiet,
                "a {height}-row terminal shrank the input from {quiet} to {mentioning} rows"
            );
            assert!(
                mentioning >= 12.min(height - 4),
                "popup of {mentioning} rows"
            );
        }
    }

    #[test]
    fn render_text_input_clamps_the_cursor_inside_the_area_width() {
        let (_, cursor) = render_text_input_rows("abcd", (0, 4), Rect::new(0, 0, 4, 3));

        assert!(cursor.x < 4, "caret at {cursor:?} left the input area");
    }

    struct TextInputShot {
        rows: Vec<String>,
        cursor: Position,
        wrote_outside_area: bool,
        caret_cell: Option<(String, bool)>,
    }

    /// Like `render_text_input_rows`, but with a backend larger than the area so
    /// an area with a non-zero origin is really drawn instead of clipped away.
    /// The backend is filled with `~` first, so untouched cells are visible.
    fn render_text_input_shot(text: &str, cursor: (usize, usize), area: Rect) -> TextInputShot {
        let bw = area.x + area.width + 3;
        let bh = area.y + area.height + 3;
        let mut terminal = Terminal::new(TestBackend::new(bw, bh)).unwrap();

        terminal
            .draw(|frame| {
                let full = frame.area();
                let filler: Vec<Line> = (0..full.height)
                    .map(|_| Line::from("~".repeat(full.width as usize)))
                    .collect();
                frame.render_widget(Paragraph::new(filler), full);
                render_text_input(text, cursor, area, frame, true);
            })
            .unwrap();

        let buf = terminal.backend().buffer().clone();
        let rows = (0..area.height)
            .map(|dy| {
                (0..area.width)
                    .map(|dx| {
                        buf.cell((area.x + dx, area.y + dy))
                            .unwrap()
                            .symbol()
                            .to_string()
                    })
                    .collect::<String>()
            })
            .collect();
        let mut wrote_outside_area = false;
        for y in 0..bh {
            for x in 0..bw {
                let inside = x >= area.x
                    && x < area.x + area.width
                    && y >= area.y
                    && y < area.y + area.height;
                if !inside && buf.cell((x, y)).unwrap().symbol() != "~" {
                    wrote_outside_area = true;
                }
            }
        }
        let pos = terminal.get_cursor_position().unwrap();
        let caret_cell = buf.cell((pos.x, pos.y)).map(|cell| {
            (
                cell.symbol().to_string(),
                cell.bg == crate::ui::theme::white(),
            )
        });

        TextInputShot {
            rows,
            cursor: pos,
            wrote_outside_area,
            caret_cell,
        }
    }

    fn text_input_probe_areas() -> [Rect; 7] {
        [
            Rect::new(0, 0, 4, 3),
            Rect::new(0, 0, 1, 1),
            Rect::new(0, 0, 1, 3),
            Rect::new(3, 2, 6, 2),
            Rect::new(3, 2, 0, 4),
            Rect::new(1, 1, 8, 1),
            Rect::new(2, 5, 12, 4),
        ]
    }

    fn text_input_probe_texts() -> Vec<String> {
        vec![
            String::new(),
            "abcd".into(),
            "ab  cd".into(),
            "the quick brown fox jumps over".into(),
            "あいう".into(),
            "あ".into(),
            "one\ntwo\n\nthree".into(),
            "x".repeat(50),
            "word ".repeat(20),
        ]
    }

    /// Every cursor of every input has to end up somewhere inside the area: the
    /// terminal is asked to put the hardware caret there, and a position outside
    /// the popup would land on unrelated UI.
    #[test]
    fn render_text_input_keeps_the_caret_inside_the_area() {
        for text in text_input_probe_texts() {
            let lines: Vec<&str> = text.split('\n').collect();
            for area in text_input_probe_areas() {
                if area.width == 0 || area.height == 0 {
                    // Nothing is drawn, so there is no caret to check.
                    continue;
                }
                for (logical, line) in lines.iter().enumerate() {
                    let len = line.chars().count();
                    for col in [0, 1.min(len), len / 2, len] {
                        let shot = render_text_input_shot(&text, (logical, col), area);
                        let Position { x, y } = shot.cursor;
                        assert!(
                            x >= area.x
                                && x < area.x + area.width
                                && y >= area.y
                                && y < area.y + area.height,
                            "text={text:?} area={area:?} cursor={logical}:{col} \
                             put the caret at {:?}",
                            shot.cursor
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn render_text_input_writes_nothing_outside_its_area() {
        for text in text_input_probe_texts() {
            let lines: Vec<&str> = text.split('\n').collect();
            for area in text_input_probe_areas() {
                for (logical, line) in lines.iter().enumerate() {
                    let len = line.chars().count();
                    for col in [0, len] {
                        let shot = render_text_input_shot(&text, (logical, col), area);
                        assert!(
                            !shot.wrote_outside_area,
                            "text={text:?} area={area:?} cursor={logical}:{col} drew outside"
                        );
                    }
                }
            }
        }
    }

    /// The row under the caret must be the wrapped row that actually holds the
    /// cursor, which is what scrolling has to get right when the text is taller
    /// than the area.
    #[test]
    fn render_text_input_scrolls_the_caret_row_into_view() {
        for text in text_input_probe_texts() {
            let lines: Vec<&str> = text.split('\n').collect();
            for area in text_input_probe_areas() {
                if area.width == 0 || area.height == 0 {
                    continue;
                }
                let rows = text_input::wrap_layout(&lines, area.width as usize);
                for (logical, line) in lines.iter().enumerate() {
                    let len = line.chars().count();
                    for col in [0, 1.min(len), len / 2, len] {
                        let shot = render_text_input_shot(&text, (logical, col), area);
                        let (vrow, _) = text_input::to_visual(&rows, &lines, (logical, col));
                        let row = rows[vrow];
                        let expected: String = lines[row.logical]
                            .chars()
                            .skip(row.start)
                            .take(row.end - row.start)
                            .flat_map(|ch| {
                                let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                                std::iter::once(ch.to_string())
                                    .chain((w > 1).then(|| " ".repeat(w - 1)))
                            })
                            .collect();
                        let drawn = &shot.rows[(shot.cursor.y - area.y) as usize];
                        let visible: String = expected.chars().take(area.width as usize).collect();
                        if expected.chars().next().is_some_and(|ch| {
                            unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0)
                                > area.width as usize
                        }) {
                            // A char wider than the whole area is dropped by the
                            // backend; covered by its own ignored test below.
                            continue;
                        }
                        assert!(
                            drawn.starts_with(&visible),
                            "text={text:?} area={area:?} cursor={logical}:{col}: \
                             caret is on row {drawn:?} but its wrapped row is {visible:?}"
                        );
                    }
                }
            }
        }
    }

    /// A caret just past a row that exactly fills the area has no cell of its
    /// own: the inverted space is truncated away and the hardware caret clamps
    /// onto the last char. The buffer still distinguishes the two positions by
    /// which cell is inverted, so this pins that much down.
    #[test]
    fn render_text_input_marks_a_caret_at_the_end_of_a_full_width_row() {
        let area = Rect::new(0, 0, 4, 3);
        let before = render_text_input_shot("abcd", (0, 3), area);
        let after = render_text_input_shot("abcd", (0, 4), area);

        assert_eq!(before.cursor, Position::new(3, 0));
        assert_eq!(before.caret_cell, Some(("d".to_string(), true)));
        assert_eq!(after.cursor, Position::new(3, 0));
        assert_eq!(after.caret_cell, Some(("d".to_string(), false)));
    }

    /// The renderer spends one cell on a tab, so the layout charging it one
    /// column keeps the caret where the text ends.
    #[test]
    fn render_text_input_spends_one_cell_on_a_tab() {
        let (rows, cursor) = render_text_input_rows("\tabc", (0, 4), Rect::new(0, 0, 6, 2));

        assert_eq!(rows[0], "\tabc  ");
        assert_eq!(cursor, Position::new(4, 0));
    }

    /// A tab-indented line must wrap like any other; laying tabs out as zero
    /// columns wide would truncate the tail instead.
    #[test]
    fn render_text_input_draws_every_char_of_a_tab_indented_line() {
        let shot = render_text_input_shot("\t\t\tabcdef", (0, 9), Rect::new(0, 0, 6, 2));

        let drawn: String = shot.rows.join("");
        assert!(drawn.contains('f'), "the tail was dropped: {:?}", shot.rows);
    }

    #[test]
    fn draft_confirm_prompt_formats_single_and_batch_targets() {
        assert_eq!(
            draft_confirm_prompt(&[11], false),
            ("Mark as ready?".to_string(), None)
        );
        assert_eq!(
            draft_confirm_prompt(&[11], true),
            ("Convert to draft?".to_string(), None)
        );
        assert_eq!(
            draft_confirm_prompt(&[11, 12], false),
            (
                "Mark 2 PRs as ready?".to_string(),
                Some("#11, #12".to_string())
            )
        );
        assert_eq!(
            draft_confirm_prompt(&[11, 12, 13, 14, 15], true),
            (
                "Convert 5 PRs to draft?".to_string(),
                Some("#11, #12, #13, #14, +1 more".to_string())
            )
        );
    }

    #[test]
    fn draft_confirm_accent_switches_to_error_for_other_authors_pr() {
        assert_eq!(draft_confirm_accent(false), PopupAccent::Action);
        assert_eq!(draft_confirm_accent(true), PopupAccent::Error);
    }

    #[test]
    fn draw_draft_confirm_shows_warning_banner_for_other_authors_pr() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 42);
        pr.is_author = false;
        pr.author = "alice".to_string();
        pr.title = "Refactor auth flow".to_string();
        pr.draft = false;
        app.set_pull_requests_for_test(vec![pr]);
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('d'),
            crossterm::event::KeyModifiers::NONE,
        ));

        let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
        terminal
            .draw(|frame| draw_draft_confirm(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rendered = (0..20)
            .map(|y| {
                (0..90)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains("PR status · Not your PR"), "{rendered}");
        assert!(rendered.contains("@alice"), "{rendered}");
        assert!(rendered.contains("Refactor auth flow"), "{rendered}");
        assert!(rendered.contains("someone else's PR"), "{rendered}");
        assert!(rendered.contains("Convert to draft?"), "{rendered}");
    }

    #[test]
    fn draw_draft_confirm_shows_batch_warning_banner_for_other_authors_prs() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut pr1 = crate::types::PullRequest::for_test("owner", "repo", 11);
        pr1.is_author = false;
        pr1.author = "alice".to_string();
        pr1.draft = true;
        let mut pr2 = crate::types::PullRequest::for_test("owner", "repo", 12);
        pr2.is_author = false;
        pr2.author = "bob".to_string();
        pr2.draft = true;
        app.set_pull_requests_for_test(vec![pr1, pr2]);
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char(' '),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('j'),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char(' '),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('d'),
            crossterm::event::KeyModifiers::NONE,
        ));

        let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
        terminal
            .draw(|frame| draw_draft_confirm(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rendered = (0..20)
            .map(|y| {
                (0..90)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains("PR status · Others' PRs"), "{rendered}");
        assert!(rendered.contains("#11 (@alice)"), "{rendered}");
        assert!(rendered.contains("#12 (@bob)"), "{rendered}");
        assert!(rendered.contains("Mark 2 PRs as ready?"), "{rendered}");
    }

    #[test]
    fn review_summary_help_line_lists_edit_and_jump_shortcuts() {
        assert_eq!(
            review_summary_help_line(false),
            popup_help(&[
                ("Enter", "submit"),
                ("e", "edit"),
                ("l", "jump"),
                ("d", "delete"),
                ("j/k", "nav"),
                ("Esc", "cancel"),
            ])
        );
        assert_eq!(
            review_summary_help_line(true),
            popup_help(&[
                ("Enter", "copy"),
                ("e", "edit"),
                ("l", "jump"),
                ("d", "delete"),
                ("j/k", "nav"),
                ("Esc", "cancel"),
            ])
        );
    }

    #[test]
    fn draw_review_summary_wraps_expanded_callout_comment_lines() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_pending_comments_for_test(vec![crate::types::PendingReviewComment {
            id: 1,
            path: "src/lib.rs".to_string(),
            line: Some(10),
            start_line: None,
            side: "RIGHT".to_string(),
            start_side: None,
            in_reply_to: None,
            body: "> [!IMPORTANT]\n> This is a deliberately very long callout review comment that must wrap inside the summary popup TAIL_MARKER".to_string(),
        }]);

        let mut terminal = Terminal::new(TestBackend::new(60, 18)).unwrap();
        terminal
            .draw(|frame| draw_review_summary(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rendered = (0..18)
            .map(|y| {
                (0..60)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(
            rendered.contains("TAIL_MARKER"),
            "expected wrapped comment tail to be visible inside review summary:\n{rendered}"
        );
    }
}
