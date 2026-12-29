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

const URL_SELECTOR_RIGHT_PADDING: u16 = 2;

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

#[cfg(test)]
fn merge_popup_help_line(popup_w: u16, posts_comment: bool) -> String {
    merge_popup_help_line_with_stack(popup_w, posts_comment, false)
}

fn merge_popup_help_line_with_stack(
    popup_w: u16,
    posts_comment: bool,
    has_stack_toggle: bool,
) -> String {
    if posts_comment {
        return fit_popup_help(
            popup_w,
            &[
                &[
                    ("Tab/S-Tab", "snippets"),
                    ("Enter", "post"),
                    ("S-Ent/C-J", "newline"),
                    ("A-E", "editor"),
                    ("Esc", "cancel"),
                ],
                &[
                    ("Tab", "snippets"),
                    ("Enter", "post"),
                    ("C-J", "newline"),
                    ("A-E", "editor"),
                    ("Esc", "cancel"),
                ],
                &[("Enter", "post"), ("C-J", "nl"), ("Esc", "cancel")],
            ],
        );
    }
    if has_stack_toggle {
        return fit_popup_help(
            popup_w,
            &[
                &[
                    ("Tab/S-Tab", "snippets/options"),
                    ("A-S", "stack"),
                    ("Enter", "merge"),
                    ("S-Ent/C-J", "newline"),
                    ("A-E", "editor"),
                    ("Esc", "cancel"),
                ],
                &[
                    ("Tab", "options"),
                    ("A-S", "stack"),
                    ("Enter", "merge"),
                    ("C-J", "newline"),
                    ("A-E", "edit"),
                    ("Esc", "cancel"),
                ],
                &[
                    ("Tab", "options"),
                    ("A-S", "stack"),
                    ("Enter", "merge"),
                    ("C-J", "nl"),
                    ("Esc", "cancel"),
                ],
                &[
                    ("Tab", "options"),
                    ("Enter", "merge"),
                    ("C-J", "nl"),
                    ("Esc", "cancel"),
                ],
                &[("Enter", "merge"), ("C-J", "nl"), ("Esc", "cancel")],
            ],
        );
    }
    fit_popup_help(
        popup_w,
        &[
            &[
                ("Tab/S-Tab", "snippets/options"),
                ("Enter", "merge"),
                ("S-Ent/C-J", "newline"),
                ("A-E", "editor"),
                ("Esc", "cancel"),
            ],
            &[
                ("Tab", "options"),
                ("Enter", "merge"),
                ("C-J", "newline"),
                ("A-E", "edit"),
                ("Esc", "cancel"),
            ],
            // Tab outranks the editor hint: it is how the method is reached.
            &[
                ("Tab", "options"),
                ("Enter", "merge"),
                ("C-J", "nl"),
                ("Esc", "cancel"),
            ],
            &[("Enter", "merge"), ("C-J", "nl"), ("Esc", "cancel")],
        ],
    )
}

fn submit_popup_help_line(popup_w: u16) -> String {
    fit_popup_help(
        popup_w,
        &[
            &[
                ("Tab/S-Tab", "switch"),
                ("Enter", "submit"),
                ("S-Ent/C-J", "newline"),
                ("A-E", "editor"),
                ("Esc", "back"),
            ],
            &[
                ("Tab", "switch"),
                ("Enter", "submit"),
                ("C-J", "newline"),
                ("A-E", "edit"),
                ("Esc", "back"),
            ],
            &[
                ("Tab", "switch"),
                ("Enter", "submit"),
                ("C-J", "nl"),
                ("Esc", "back"),
            ],
            &[("Enter", "submit"), ("C-J", "nl"), ("Esc", "back")],
        ],
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommentDeliveryMode {
    PostImmediately,
    AddToPendingReview,
    CopyPrompt,
}

fn comment_delivery_mode(
    local_mode: bool,
    reviewing: bool,
    target: &CommentTarget,
) -> CommentDeliveryMode {
    let supports_pending = matches!(
        target,
        CommentTarget::Line { .. } | CommentTarget::File { .. } | CommentTarget::Reply { .. }
    );
    if reviewing && supports_pending {
        CommentDeliveryMode::AddToPendingReview
    } else if local_mode {
        CommentDeliveryMode::CopyPrompt
    } else {
        CommentDeliveryMode::PostImmediately
    }
}

fn comment_popup_title(mode: CommentDeliveryMode, target_hint: &str) -> String {
    let prefix = match mode {
        CommentDeliveryMode::PostImmediately => "Comment (posts now)",
        CommentDeliveryMode::AddToPendingReview => "Pending Review",
        CommentDeliveryMode::CopyPrompt => "Copy Prompt",
    };
    if target_hint.is_empty() {
        format!(" {prefix} ")
    } else {
        format!(" {prefix} · {target_hint} ")
    }
}

fn comment_popup_help_line(preview: bool, popup_w: u16, mode: CommentDeliveryMode) -> String {
    if preview {
        return popup_help(&[("A-P", "edit"), ("Esc", "cancel")]);
    }
    let submit_label = match mode {
        CommentDeliveryMode::PostImmediately => "post",
        CommentDeliveryMode::AddToPendingReview => "add",
        CommentDeliveryMode::CopyPrompt => "copy",
    };
    fit_popup_help(
        popup_w,
        &[
            &[
                ("Enter", submit_label),
                ("S-Ent/C-J", "newline"),
                ("A-E", "editor"),
                ("A-P", "preview"),
                ("Esc", "cancel"),
            ],
            &[
                ("Enter", submit_label),
                ("C-J", "nl"),
                ("A-E", "editor"),
                ("A-P", "preview"),
                ("Esc", "cancel"),
            ],
            &[
                ("Enter", submit_label),
                ("C-J", "nl"),
                ("A-P", "preview"),
                ("Esc", "cancel"),
            ],
            &[("Enter", submit_label), ("C-J", "nl"), ("Esc", "cancel")],
        ],
    )
}

pub(crate) fn render_text_input(
    text: &str,
    cursor: (usize, usize),
    area: Rect,
    frame: &mut Frame,
    show_cursor: bool,
) {
    let text_style = crate::ui::theme::input_text();
    let cursor_style = crate::ui::theme::input_caret();
    let w = area.width as usize;
    let h = area.height as usize;

    if w == 0 || h == 0 {
        return;
    }

    let lines: Vec<&str> = text.split('\n').collect();
    let rows = text_input::wrap_layout(&lines, w);
    let (cursor_row, cursor_col) = text_input::to_visual(&rows, &lines, cursor);

    // Scroll so the caret's row is on screen.
    let scroll = cursor_row.saturating_sub(h.saturating_sub(1));

    let visible: Vec<Line> = rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(h)
        .map(|(idx, row)| {
            let chars: Vec<char> = lines[row.logical]
                .chars()
                .skip(row.start)
                .take(row.end - row.start)
                .collect();
            let caret = (show_cursor && idx == cursor_row).then_some(cursor_col);

            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut col = 0usize;
            for ch in chars {
                let style = if caret == Some(col) {
                    cursor_style
                } else {
                    text_style
                };
                spans.push(Span::styled(ch.to_string(), style));
                col += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            }
            // A caret past the last char has no cell of its own to invert.
            if caret.is_some_and(|c| c >= col) {
                spans.push(Span::styled(" ", cursor_style));
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(visible), area);

    if show_cursor {
        frame.set_cursor_position((
            area.x + cursor_col.min(w.saturating_sub(1)) as u16,
            area.y + (cursor_row - scroll) as u16,
        ));
    }
}

pub(super) fn draw_comment_list_popup(frame: &mut Frame, app: &App) {
    let items = app.comment_list_items();
    let total_for_filter = app.total_comment_list_count_for_filter();
    let filter = app.comment_list_filter();
    let comments_loading = app.is_comments_loading();
    let show_loading = comments_loading && total_for_filter == 0;
    let area = app.content_area(frame.area());
    let (popup_w, popup_h) = large_popup_size(area);
    let resolved_hidden = app.hide_resolved_comments() && items.len() < total_for_filter;
    let filter_suffix = match filter {
        crate::app::CommentListFilter::All => "",
        crate::app::CommentListFilter::Inline => " · Inline",
        crate::app::CommentListFilter::Pr => " · PR",
        crate::app::CommentListFilter::Reviews => " · Reviews",
    };
    let sort_suffix = format!(
        " · {}{}",
        app.comment_list_sort_key().label(),
        app.comment_list_sort_dir().icon()
    );
    let title = if show_loading {
        format!(
            " Comments{filter_suffix} ({} loading){sort_suffix} ",
            app.spinner_frame()
        )
    } else if resolved_hidden {
        format!(
            " Comments{filter_suffix} ({}/{}){sort_suffix} ",
            items.len(),
            total_for_filter
        )
    } else {
        format!(" Comments{filter_suffix} ({}){sort_suffix} ", items.len())
    };
    let selected = app.comment_list_index().min(items.len().saturating_sub(1));
    let selected_is_thread = matches!(
        items.get(selected),
        Some(crate::app::CommentListItem::Thread(_))
    );
    let help = comment_list_popup_help_line_for_width(popup_w, resolved_hidden, selected_is_thread);
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        PopupAccent::Info,
    );
    let panes = discussion_panes(inner);
    let detail_focused = app.discussion_detail_focused() || panes.list.is_none();

    if let Some(area) = panes.list {
        let list_title = match filter {
            crate::app::CommentListFilter::All => " Comments ",
            crate::app::CommentListFilter::Inline => " Threads ",
            crate::app::CommentListFilter::Pr => " PR Comments ",
            crate::app::CommentListFilter::Reviews => " Reviews ",
        };
        let lines = if show_loading {
            vec![Line::from(Span::styled(
                format!("  {} Loading comments…", app.spinner_frame()),
                Style::default().fg(crate::ui::theme::yellow()),
            ))]
        } else {
            items
                .iter()
                .enumerate()
                .map(|(i, item)| comment_list_summary_line(*item, i == selected))
                .collect::<Vec<_>>()
        };
        render_discussion_list(
            frame,
            app,
            area,
            list_title,
            &lines,
            selected,
            !detail_focused,
        );
    }

    app.clear_markdown_details_popup_rows();
    let detail_inner = discussion_panel_inner(panes.detail);
    let mut image_positions = Vec::new();
    let lines = items.get(selected).map_or_else(
        || {
            if show_loading {
                vec![Line::from(Span::styled(
                    format!("{} Loading comments…", app.spinner_frame()),
                    Style::default().fg(crate::ui::theme::yellow()),
                ))]
            } else {
                vec![Line::from(Span::styled("No comments", dim_style()))]
            }
        },
        |item| match item {
            crate::app::CommentListItem::Thread(thread) => comment_thread_detail_lines_with_images(
                thread,
                detail_inner.width as usize,
                app,
                &mut image_positions,
                0,
            ),
            crate::app::CommentListItem::PrComment(comment) => pr_comment_detail_lines_with_images(
                comment,
                detail_inner.width as usize,
                app,
                &mut image_positions,
            ),
        },
    );
    app.set_comment_detail_max_scroll(
        selected,
        discussion_detail_end(
            lines.len(),
            detail_inner.height as usize,
            app.markdown_details_popup_has_rows(),
        ),
    );
    render_discussion_detail_with_images(
        frame,
        panes.detail,
        " Discussion ",
        &lines,
        app.comment_list_scroll(),
        detail_focused,
        DetailImageRender {
            app,
            image_positions: &image_positions,
        },
    );
}

fn comment_list_summary_line(
    item: crate::app::CommentListItem<'_>,
    selected: bool,
) -> Line<'static> {
    match item {
        crate::app::CommentListItem::Thread(thread) => {
            comment_thread_summary_line(thread, selected)
        }
        crate::app::CommentListItem::PrComment(comment) => {
            pr_comment_summary_line(comment, selected)
        }
    }
}

fn pr_comment_type_meta(
    comment_type: &crate::types::PrCommentType,
) -> (&'static str, Color, &'static str, &'static str) {
    use crate::types::ReviewerState;
    use crate::ui::icons;

    match comment_type {
        crate::types::PrCommentType::IssueComment => (
            icons::comment_symbol(),
            crate::ui::theme::cyan(),
            "PR",
            "PR comment",
        ),
        crate::types::PrCommentType::ReviewSummary(state) => match state.as_str() {
            "APPROVED" => (
                icons::reviewer_state_symbol(ReviewerState::Approved),
                crate::ui::theme::green(),
                "Approved",
                "Review · approved",
            ),
            "CHANGES_REQUESTED" => (
                icons::reviewer_state_symbol(ReviewerState::ChangesRequested),
                crate::ui::theme::red(),
                "Changes",
                "Review · changes requested",
            ),
            "DISMISSED" => (
                icons::reviewer_state_symbol(ReviewerState::Dismissed),
                crate::ui::theme::dark_gray(),
                "Dismissed",
                "Review · dismissed",
            ),
            _ => (
                icons::reviewer_state_symbol(ReviewerState::Commented),
                crate::ui::theme::yellow(),
                "Review",
                "Review",
            ),
        },
    }
}

fn short_commit_sha(sha: &str) -> &str {
    let end = sha.char_indices().nth(7).map_or(sha.len(), |(idx, _)| idx);
    &sha[..end]
}

fn pr_comment_summary_line(comment: &crate::types::PrComment, selected: bool) -> Line<'static> {
    let marker = selection_marker(selected);
    let (icon, icon_color, kind_label, _) = pr_comment_type_meta(&comment.comment_type);
    let state = if comment.is_minimized {
        format!(" {}", crate::ui::icons::outdated_symbol())
    } else {
        String::new()
    };
    let author = author_mention(&comment.author);
    let preview = replace_emoji_shortcodes(
        comment
            .body
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim(),
    );
    let style = comment_thread_summary_style(selected, comment.is_minimized);
    let mut spans = vec![
        Span::raw(marker),
        Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
        Span::styled(
            kind_label.to_string(),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::styled(state, dim_style()),
        Span::styled(" │ ", dim_style()),
        Span::styled(author, dim_style()),
    ];
    if !preview.is_empty() {
        spans.push(Span::styled(" │ ", dim_style()));
        spans.push(Span::raw(preview.into_owned()));
    } else if let Some(commit_id) = comment.commit_id.as_deref() {
        spans.push(Span::styled(" │ ", dim_style()));
        spans.push(Span::styled(
            format!("at {}", short_commit_sha(commit_id)),
            dim_style(),
        ));
    }
    Line::from(spans).style(style)
}

fn comment_thread_icon_meta(thread: &crate::types::CommentThread) -> (&'static str, Color) {
    if thread.is_resolved || thread.is_outdated {
        (
            crate::ui::icons::comment_symbol(),
            crate::ui::theme::dark_gray(),
        )
    } else {
        (
            crate::ui::icons::unresolved_comment_symbol(),
            fg_comment_header(),
        )
    }
}

fn comment_thread_summary_line(
    thread: &crate::types::CommentThread,
    selected: bool,
) -> Line<'static> {
    let marker = selection_marker(selected);
    let (icon, icon_color) = comment_thread_icon_meta(thread);
    let basename = thread.path.rsplit('/').next().unwrap_or(&thread.path);
    let line = thread
        .line
        .or(thread.original_line)
        .map(|line| format!(":{line}"))
        .unwrap_or_default();
    let author = thread
        .comments
        .first()
        .map(|comment| comment.author.as_str())
        .unwrap_or("?");
    let preview = thread
        .comments
        .first()
        .and_then(|comment| comment.body.lines().next())
        .unwrap_or("");
    let state = if thread.is_resolved {
        format!(
            " {}",
            crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Success)
        )
    } else if thread.is_outdated {
        format!(" {}", crate::ui::icons::outdated_symbol())
    } else {
        String::new()
    };
    let replies = thread.comments.len().saturating_sub(1);
    let suffix = if replies > 0 {
        format!(" +{replies}")
    } else {
        String::new()
    };
    let author = author_mention(author);
    let style = comment_thread_summary_style(selected, thread.is_resolved || thread.is_outdated);
    let mut spans = vec![
        Span::raw(marker),
        Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
    ];
    spans.extend([
        Span::styled(
            format!("{basename}{line}"),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::styled(state, dim_style()),
        Span::styled(" │ ", dim_style()),
        Span::styled(format!("{author}{suffix}"), dim_style()),
        Span::styled(" │ ", dim_style()),
        Span::raw(preview.to_string()),
    ]);
    Line::from(spans).style(style)
}

fn comment_thread_summary_style(selected: bool, inactive: bool) -> Style {
    if selected {
        normal_style().bg(cursor_bg()).add_modifier(Modifier::BOLD)
    } else if inactive {
        dim_style()
    } else {
        normal_style()
    }
}

fn append_markdown_content_blocks(
    output: &mut Vec<Line<'static>>,
    image_positions: &mut Vec<ImagePlacement>,
    body: &str,
    width: usize,
    bar: &Span<'static>,
    app: &App,
    row_offset: usize,
) {
    let body_width = width.saturating_sub(bar.width()).max(1);
    for section in app.markdown_sections(body) {
        if section.text.trim().is_empty() {
            continue;
        }
        let start = output.len();
        for block in cached_markdown_to_content_blocks(
            &section.text,
            fg_markdown_body(),
            None,
            app.comments_version(),
            Some((app.syntax_set(), app.theme())),
        ) {
            match block {
                ContentBlock::Text(line) => {
                    let wrapped_lines = if is_rendered_table_line(&line) {
                        vec![line]
                    } else {
                        wrap_line(line, body_width)
                    };
                    for wrapped in wrapped_lines {
                        let mut spans = vec![bar.clone()];
                        spans.extend(wrapped.spans);
                        output.push(Line::from(spans));
                    }
                }
                ContentBlock::Table(table) => {
                    let layout = super::table_images::layout_table(&table, body_width, app);
                    let start = output.len();
                    for line in layout.lines {
                        let mut spans = vec![bar.clone()];
                        spans.extend(line.spans);
                        output.push(Line::from(spans));
                    }
                    image_positions.extend(layout.images.into_iter().map(|mut image| {
                        image.row += start;
                        image.column += bar.width();
                        image
                    }));
                }
                ContentBlock::Image { url, alt } => {
                    app.request_image_fetch(&url);
                    let picker = app.image_picker_ref();
                    let mut cache = app.image_cache().borrow_mut();
                    let (is_loaded, is_video, slot_rows, placeholder) = match cache.get_mut(&url) {
                        Some(state) if matches!(&*state, ImageState::Loaded(_)) => {
                            app.protect_image_for_frame(&url);
                            let slot_rows = image_slot_rows_for_state(
                                Some(state),
                                u16::try_from(width).unwrap_or(u16::MAX),
                                picker,
                            );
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
                        append_popup_media_lines(output, bar, &url, &placeholder, VIDEO_HEIGHT);
                    } else {
                        let start = output.len();
                        for row in 0..slot_rows {
                            output.push(if row == 0 && !is_loaded {
                                Line::from(Span::styled(
                                    placeholder.clone(),
                                    Style::default().fg(crate::ui::theme::dark_gray()),
                                ))
                            } else {
                                Line::from("")
                            });
                        }
                        if is_loaded {
                            image_positions.push(ImagePlacement {
                                row: start,
                                column: 0,
                                width,
                                height: slot_rows,
                                url,
                            });
                        }
                    }
                }
                ContentBlock::Video { url, alt } => {
                    let label = if alt.is_empty() { "video" } else { &alt };
                    append_popup_media_lines(
                        output,
                        bar,
                        &url,
                        &format!("{}{label}", crate::ui::icons::video_marker()),
                        VIDEO_HEIGHT,
                    );
                }
                ContentBlock::CodeSnippet {
                    url,
                    path,
                    start_line,
                    end_line,
                } => {
                    app.request_snippet_fetch(&url);
                    let line_label = end_line.map_or_else(
                        || format!("L{start_line}"),
                        |end| format!("L{start_line}-L{end}"),
                    );
                    let border_style =
                        Style::default().fg(crate::ui::theme::code_block_border_fg());
                    output.push(Line::from(vec![
                        bar.clone(),
                        Span::styled(format!("╭─ {path}#{line_label}"), border_style),
                    ]));
                    let cache = app.snippet_cache().borrow();
                    match cache.peek(&url) {
                        Some(crate::app::SnippetState::Loading) => output.push(Line::from(vec![
                            bar.clone(),
                            Span::styled("│", border_style),
                        ])),
                        Some(crate::app::SnippetState::Loaded(snippet_lines)) => {
                            for line in highlight_code_snippet_lines(
                                &path,
                                snippet_lines,
                                start_line,
                                end_line,
                                app.syntax_set(),
                                app.theme(),
                            ) {
                                for wrapped in wrap_line(line, body_width) {
                                    let mut spans = vec![bar.clone()];
                                    spans.extend(wrapped.spans);
                                    output.push(Line::from(spans));
                                }
                            }
                        }
                        Some(crate::app::SnippetState::Failed) => output.push(Line::from(vec![
                            bar.clone(),
                            Span::styled(
                                "│ (failed to load)",
                                Style::default().fg(crate::ui::theme::dark_gray()),
                            ),
                        ])),
                        None => output.push(Line::from(vec![
                            bar.clone(),
                            Span::styled("│ …", border_style),
                        ])),
                    }
                    drop(cache);
                    output.push(Line::from(vec![
                        bar.clone(),
                        Span::styled("╰───", border_style),
                    ]));
                }
                ContentBlock::Suggestion { lines } => {
                    let suggestion_bg = bg_added();
                    output.push(Line::from(vec![
                        bar.clone(),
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
                    ]));
                    if lines.is_empty() {
                        output.push(Line::from(vec![
                            bar.clone(),
                            Span::styled(
                                "  ▎",
                                Style::default()
                                    .fg(crate::ui::theme::green())
                                    .bg(suggestion_bg),
                            ),
                        ]));
                    } else {
                        for line in lines {
                            output.push(Line::from(vec![
                                bar.clone(),
                                Span::styled(
                                    "  ▎",
                                    Style::default()
                                        .fg(crate::ui::theme::green())
                                        .bg(suggestion_bg),
                                ),
                                Span::styled(
                                    format!("+ {line}"),
                                    Style::default()
                                        .fg(crate::ui::theme::palette().suggestion_fg)
                                        .bg(suggestion_bg),
                                ),
                            ]));
                        }
                    }
                }
            }
        }
        if let Some(key) = section.toggle {
            app.register_markdown_details_popup_rows(
                row_offset + start..row_offset + output.len(),
                key,
            );
        }
    }
}

fn append_popup_media_lines(
    output: &mut Vec<Line<'static>>,
    bar: &Span<'static>,
    url: &str,
    label: &str,
    height: u16,
) {
    let media_lines = [
        label.to_string(),
        format!("   {url}"),
        "   Enter: open".to_string(),
        String::new(),
    ];
    for (index, text) in media_lines.into_iter().enumerate() {
        let mut spans = vec![bar.clone()];
        if !text.is_empty() {
            spans.push(Span::styled(
                text,
                Style::default().fg(crate::ui::theme::palette().media_link_fg),
            ));
        }
        output.push(Line::from(spans));
        if index + 1 >= height as usize {
            break;
        }
    }
}

#[cfg(test)]
fn comment_thread_detail_lines(
    thread: &crate::types::CommentThread,
    width: usize,
    app: &App,
) -> Vec<Line<'static>> {
    let mut image_positions = Vec::new();
    comment_thread_detail_lines_with_images(thread, width, app, &mut image_positions, 0)
}

fn comment_thread_detail_lines_with_images(
    thread: &crate::types::CommentThread,
    width: usize,
    app: &App,
    image_positions: &mut Vec<ImagePlacement>,
    row_offset: usize,
) -> Vec<Line<'static>> {
    use crate::types::{DiffLine as DL, format_datetime};

    let line = thread
        .line
        .or(thread.original_line)
        .map(|line| format!(":{line}"))
        .unwrap_or_default();
    let state = if thread.is_resolved {
        "  [resolved]"
    } else if thread.is_outdated {
        "  [outdated]"
    } else {
        ""
    };
    let (icon, icon_color) = comment_thread_icon_meta(thread);
    let icon_span = Span::styled(format!("{icon} "), Style::default().fg(icon_color));
    let path_width = width
        .saturating_sub(icon_span.width())
        .saturating_sub(state.len());
    let mut lines = vec![Line::from(vec![
        icon_span,
        Span::styled(
            truncate_str(&format!("{}{line}", thread.path), path_width),
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(state, dim_style()),
    ])];

    let snippet = extract_code_context(thread, app.diff_files(), 1);
    if !snippet.is_empty() {
        let syntax = find_syntax(&thread.path, app.syntax_set());
        let quote_bar = Span::styled("▎", Style::default().fg(fg_code_quote_bar()));
        for (diff_line, line_label) in snippet {
            let mut spans = vec![quote_bar.clone()];
            match diff_line {
                DL::Context(content) => {
                    spans.push(Span::styled(
                        format!("{line_label}  "),
                        Style::default().fg(fg_line_number()).bg(bg_context()),
                    ));
                    spans.extend(highlight_context(&content, syntax, app));
                }
                DL::Added(content) => {
                    spans.push(Span::styled(
                        format!("{line_label} +"),
                        Style::default()
                            .fg(crate::ui::theme::green())
                            .bg(bg_added()),
                    ));
                    spans.extend(highlight_content(&content, syntax, app, Some(bg_added())));
                }
                DL::Removed(content) => {
                    spans.push(Span::styled(
                        format!("{line_label} -"),
                        Style::default()
                            .fg(crate::ui::theme::red())
                            .bg(bg_removed()),
                    ));
                    spans.extend(highlight_content(&content, syntax, app, Some(bg_removed())));
                }
                DL::Header(content) => spans.push(Span::styled(content, dim_style())),
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::from(""));
    }

    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));
    for (index, comment) in thread.comments.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        lines.push(card_header(
            comment.author.trim_start_matches('@'),
            &format_datetime(&comment.created_at),
            width,
        ));
        if comment.body.trim().is_empty() {
            lines.push(Line::from(vec![
                bar.clone(),
                Span::styled("(empty)", dim_style()),
            ]));
        } else {
            append_markdown_content_blocks(
                &mut lines,
                image_positions,
                &comment.body,
                width,
                &bar,
                app,
                row_offset,
            );
        }
        if let Some(reactions) = format_reactions(&comment.reactions) {
            lines.push(reactions);
        }
    }
    lines
}

#[cfg(test)]
fn pr_comment_detail_lines(
    comment: &crate::types::PrComment,
    width: usize,
    app: &App,
) -> Vec<Line<'static>> {
    let mut image_positions = Vec::new();
    pr_comment_detail_lines_with_images(comment, width, app, &mut image_positions)
}

fn pr_comment_detail_lines_with_images(
    comment: &crate::types::PrComment,
    width: usize,
    app: &App,
    image_positions: &mut Vec<ImagePlacement>,
) -> Vec<Line<'static>> {
    use crate::types::format_datetime;

    let (icon, icon_color, _, detail_label) = pr_comment_type_meta(&comment.comment_type);
    let state = if comment.is_minimized {
        "  [minimized]"
    } else {
        ""
    };
    let mut header_spans = vec![
        Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
        Span::styled(
            detail_label.to_string(),
            Style::default().fg(icon_color).add_modifier(Modifier::BOLD),
        ),
    ];
    if let Some(commit_id) = comment.commit_id.as_deref() {
        header_spans.push(Span::styled(
            format!("  at {}", short_commit_sha(commit_id)),
            dim_style(),
        ));
    }
    if !state.is_empty() {
        header_spans.push(Span::styled(state, dim_style()));
    }
    let mut lines = vec![
        Line::from(header_spans),
        card_header(
            comment.author.trim_start_matches('@'),
            &format_datetime(&comment.created_at),
            width,
        ),
    ];

    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));
    if comment.body.trim().is_empty() {
        lines.push(Line::from(vec![
            bar.clone(),
            Span::styled("(no body)", dim_style()),
        ]));
    } else {
        append_markdown_content_blocks(
            &mut lines,
            image_positions,
            &comment.body,
            width,
            &bar,
            app,
            0,
        );
    }

    if let Some(reactions) = format_reactions(&comment.reactions) {
        lines.push(reactions);
    }

    if matches!(
        comment.comment_type,
        crate::types::PrCommentType::ReviewSummary(_)
    ) && let Some(review_id) = comment.review_id
    {
        let thread_count = app.inline_thread_count_for_review(review_id);
        if thread_count > 0 {
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                bar,
                Span::styled(
                    format!(
                        "{thread_count} inline thread{}",
                        if thread_count == 1 { "" } else { "s" }
                    ),
                    dim_style(),
                ),
            ]));
        }
    }

    lines
}

pub(super) fn draw_global_search_popup(frame: &mut Frame, app: &App) {
    let results = app.global_search_results();
    let area = app.content_area(frame.area());
    let (popup_w, popup_h) = large_popup_size(area);
    let capped = results.len() >= 1000;
    let title = if capped {
        format!(" Global Search ({}+ matches) ", results.len())
    } else {
        format!(" Global Search ({} matches) ", results.len())
    };
    let help = popup_help(&[("j/k", "move"), ("Enter", "jump"), ("Esc", "close")]);
    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        PopupAccent::Action,
    );

    let selected = app.global_search_index();
    let max_w = inner.width.saturating_sub(4) as usize;
    let visible_height = inner.height as usize;
    let scroll = selection_scroll_offset(
        app.popup_list_scroll(),
        selected,
        results.len(),
        visible_height,
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(visible_height);

    let visible_items: Vec<ListItem> = results
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible_height)
        .map(|(i, (_, _, preview))| {
            let is_sel = i == selected;
            let marker = selection_marker(is_sel);
            let label = format!("{marker}{preview}");
            let label = truncate_str(&label, max_w);
            let style = if is_sel {
                selected_style(PopupAccent::Action)
            } else {
                normal_style()
            };
            let item = ListItem::new(Line::from(Span::styled(label, style)));
            if is_sel {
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
        results.len(),
        visible_height,
        scroll,
        true,
    );
}

pub(crate) fn draw_confirmation_popup(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    message: &str,
    detail: Option<Span<'static>>,
    help: &str,
    width_hint: u16,
) {
    use unicode_width::UnicodeWidthStr;

    let detail_width = detail
        .as_ref()
        .map(|span| span.content.width())
        .unwrap_or(0);
    let content_width = message.width().max(detail_width);
    let required_width = title
        .width()
        .saturating_add(2)
        .max(help.trim().width().saturating_add(2))
        .max(content_width.saturating_add(4))
        .min(u16::MAX as usize) as u16;
    let popup_width = width_hint
        .max(required_width)
        .min(area.width.saturating_sub(4));
    let height = if detail.is_some() { 6 } else { 5 };
    let inner = render_popup_shell(
        frame,
        area,
        popup_width,
        height,
        title,
        help,
        PopupAccent::Action,
    );

    let mut lines = vec![Line::from(Span::styled(
        message,
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD),
    ))];
    if let Some(detail) = detail {
        lines.push(Line::from(detail));
    }
    let content_height = (lines.len() as u16).min(inner.height);
    if content_height == 0 || inner.width == 0 {
        return;
    }
    let content_area = Rect::new(
        inner.x,
        inner.y + inner.height.saturating_sub(content_height) / 2,
        inner.width,
        content_height,
    );
    frame.render_widget(
        Paragraph::new(Text::from(lines)).alignment(ratatui::layout::Alignment::Center),
        content_area,
    );
}

pub(crate) fn draw_leave_review_confirm(frame: &mut Frame, app: &App) {
    let count = app.pending_review_comments().len();
    let message = if count > 0 {
        format!("Discard {count} pending comments?")
    } else {
        "Leave review mode?".to_string()
    };

    let (title, action) = if app.leave_review_confirm() == Some(LeaveReview::App) {
        (" Quit ", "quit")
    } else {
        (" Leave review ", "leave")
    };
    let help = popup_help(&[("Enter/y", action), ("Esc/n", "stay")]);
    draw_confirmation_popup(
        frame,
        app.content_area(frame.area()),
        title,
        &message,
        None,
        &help,
        32,
    );
}

pub(crate) fn draw_rerequest_confirm(frame: &mut Frame, app: &App) {
    let Screen::Review(idx) = *app.screen() else {
        return;
    };
    let Some(pr) = app.pull_requests().get(idx) else {
        return;
    };
    let (reviewers, team_reviewers) = pr.rerequest_targets();
    let names = reviewers
        .into_iter()
        .chain(team_reviewers)
        .collect::<Vec<_>>()
        .join(", ");

    let help = popup_help(&[("Enter/y", "send"), ("Esc/n", "cancel")]);
    draw_confirmation_popup(
        frame,
        app.content_area(frame.area()),
        " Re-request review ",
        "Ask for review again?",
        Some(Span::styled(
            names,
            Style::default().fg(crate::ui::theme::yellow()),
        )),
        &help,
        32,
    );
}

fn draft_confirm_prompt(targets: &[u64], make_draft: bool) -> (String, Option<String>) {
    let action = if targets.len() > 1 {
        if make_draft {
            format!("Convert {} PRs to draft?", targets.len())
        } else {
            format!("Mark {} PRs as ready?", targets.len())
        }
    } else if make_draft {
        "Convert to draft?".to_string()
    } else {
        "Mark as ready?".to_string()
    };
    let detail = if targets.len() > 1 {
        let shown: Vec<String> = targets
            .iter()
            .take(4)
            .map(|number| format!("#{number}"))
            .collect();
        let summary = if targets.len() > 4 {
            format!("{}, +{} more", shown.join(", "), targets.len() - 4)
        } else {
            shown.join(", ")
        };
        Some(summary)
    } else {
        None
    };
    (action, detail)
}

fn draft_confirm_accent(has_other_author: bool) -> PopupAccent {
    if has_other_author {
        PopupAccent::Error
    } else {
        PopupAccent::Action
    }
}

pub(crate) fn draw_draft_confirm(frame: &mut Frame, app: &App) {
    let (action, detail) = if let Some(target) = app.draft_confirm_target() {
        let numbers: Vec<u64> = target
            .targets
            .iter()
            .map(|(_, _, number)| *number)
            .collect();
        draft_confirm_prompt(&numbers, target.make_draft)
    } else {
        let pr = match app.pull_requests().get(app.selected_index()) {
            Some(pr) => pr,
            None => return,
        };
        draft_confirm_prompt(&[pr.number], !pr.draft)
    };

    let help = popup_help(&[("Enter/y", "confirm"), ("Esc/n", "cancel")]);
    let other_author_warnings = app.draft_other_author_warnings();
    if other_author_warnings.is_empty() {
        let detail =
            detail.map(|text| Span::styled(text, Style::default().fg(crate::ui::theme::yellow())));
        draw_confirmation_popup(
            frame,
            app.content_area(frame.area()),
            " PR status ",
            &action,
            detail,
            &help,
            32,
        );
        return;
    }

    use unicode_width::UnicodeWidthStr;

    let area = app.content_area(frame.area());
    let title = app.draft_confirm_title();
    let max_popup_w = area.width.saturating_sub(4);
    let content_width = other_author_warnings
        .iter()
        .map(|line| line.width())
        .max()
        .unwrap_or(0)
        .max(action.width())
        .max(detail.as_ref().map_or(0, |text| text.width()));
    let required_w = title
        .width()
        .saturating_add(2)
        .max(help.trim().width().saturating_add(2))
        .max(content_width.saturating_add(4))
        .min(u16::MAX as usize) as u16;
    let popup_w = required_w.clamp(50, 88).min(max_popup_w);
    let inner_w = popup_w.saturating_sub(4) as usize;

    let total = other_author_warnings.len();
    let wrapped_warnings: Vec<Line<'static>> = other_author_warnings
        .into_iter()
        .enumerate()
        .flat_map(|(idx, line)| {
            let style = if idx == 0 {
                Style::default()
                    .fg(crate::ui::theme::red())
                    .add_modifier(Modifier::BOLD)
            } else if idx + 1 == total {
                Style::default().fg(crate::ui::theme::yellow())
            } else {
                normal_style().add_modifier(Modifier::BOLD)
            };
            wrap_line(Line::from(Span::styled(line, style)), inner_w)
        })
        .collect();

    let prompt_rows = if detail.is_some() { 2u16 } else { 1u16 };
    let popup_h =
        (wrapped_warnings.len() as u16 + 1 + prompt_rows + 2).min(area.height.saturating_sub(4));
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        draft_confirm_accent(true),
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(wrapped_warnings.len() as u16),
        Constraint::Length(1),
        Constraint::Min(prompt_rows),
    ])
    .split(inner);

    frame.render_widget(Paragraph::new(wrapped_warnings), chunks[0]);

    let mut prompt_lines = vec![Line::from(Span::styled(
        action,
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD),
    ))];
    if let Some(detail) = detail {
        prompt_lines.push(Line::from(Span::styled(
            detail,
            Style::default().fg(crate::ui::theme::yellow()),
        )));
    }
    frame.render_widget(
        Paragraph::new(Text::from(prompt_lines)).alignment(ratatui::layout::Alignment::Center),
        chunks[2],
    );
}

const CLOSE_CONFIRM_MIN_WIDTH: u16 = 32;
const CLOSE_CONFIRM_MAX_WIDTH: u16 = 60;

/// Branch names can be long, so the popup grows to fit and then clips. Naming
/// the branch is the point: the deletion is what cannot be undone.
fn close_confirm_layout(head_ref_name: &str) -> (u16, u16, Option<String>) {
    if head_ref_name.is_empty() {
        return (CLOSE_CONFIRM_MIN_WIDTH, 5, None);
    }
    // Terminal columns, not characters: a CJK branch name is twice as wide as
    // it is long, and sizing by `chars()` would clip the very name the popup
    // exists to show.
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

    let budget = usize::from(CLOSE_CONFIRM_MAX_WIDTH - 4);
    let branch = if head_ref_name.width() > budget {
        let mut kept = String::new();
        let mut used = 0;
        for ch in head_ref_name.chars() {
            let w = ch.width().unwrap_or(0);
            // "…" costs one column, so stop while it still fits.
            if used + w > budget - 1 {
                break;
            }
            kept.push(ch);
            used += w;
        }
        kept.push('…');
        kept
    } else {
        head_ref_name.to_string()
    };
    let width = u16::try_from(branch.width() + 4)
        .unwrap_or(CLOSE_CONFIRM_MAX_WIDTH)
        .clamp(CLOSE_CONFIRM_MIN_WIDTH, CLOSE_CONFIRM_MAX_WIDTH);
    (width, 6, Some(branch))
}

pub(crate) fn draw_close_confirm(frame: &mut Frame, app: &App) {
    let head_ref_name = app
        .close_confirm_pr()
        .map(|pr| pr.head_ref_name.as_str())
        .unwrap_or("");
    let (width, _height, branch) = close_confirm_layout(head_ref_name);

    let help = popup_help(&[("Enter/y", "confirm"), ("Esc/n", "cancel")]);
    let detail =
        branch.map(|branch| Span::styled(branch, Style::default().fg(crate::ui::theme::yellow())));
    draw_confirmation_popup(
        frame,
        app.content_area(frame.area()),
        " Close pull request ",
        if detail.is_some() {
            "Close PR and delete branch?"
        } else {
            "Close PR?"
        },
        detail,
        &help,
        width,
    );
}

pub(crate) fn draw_background_agent_stop_confirm(frame: &mut Frame, app: &App) {
    let Some(number) = app.background_agent_stop_confirm() else {
        return;
    };
    let help = popup_help(&[("Enter/y", "stop"), ("Esc/n", "cancel")]);
    draw_confirmation_popup(
        frame,
        app.content_area(frame.area()),
        " Background agent ",
        &format!("Stop agent for PR #{number}?"),
        Some(Span::styled("Worktree changes will be kept.", dim_style())),
        &help,
        32,
    );
}

pub(super) fn draw_submit_popup(frame: &mut Frame, app: &App) {
    let pending = app.pending_review_comments();
    let count = pending.len();
    let area = app.content_area(frame.area());
    let (popup_w, _) = large_popup_size(area);
    let submit_body = app.submit_body();
    // Wrapped rows, not newlines: one long paragraph needs the same room as the
    // same text split across lines.
    let body_h = text_input::body_height(&submit_body, large_popup_inner_width(area), 3, 8);
    let base_h = body_h + 2 + 1; // body + blank + event selector
    let comment_h = if count > 0 {
        1 + count.min(5) as u16
    } else {
        0
    }; // separator + list
    let popup_h = (base_h + comment_h + 2).min(area.height.saturating_sub(4)); // +2 for borders
    let title = format!(" Submit Review ({count} comments) ");
    let help = submit_popup_help_line(popup_w);
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &help,
        PopupAccent::Action,
    );

    let mut constraints = vec![
        Constraint::Length(body_h), // Body input (multi-line)
        Constraint::Length(1),      // blank
        Constraint::Length(1),      // Event selector
    ];
    if count > 0 {
        constraints.push(Constraint::Length(1)); // separator
        constraints.push(Constraint::Min(1)); // comment list
    }

    let chunks = Layout::vertical(constraints).split(inner);

    // Body input
    let show_body_cursor = app.submit_focus() == SubmitFocus::Body;
    render_text_input(
        &submit_body,
        app.submit_body_cursor(),
        chunks[0],
        frame,
        show_body_cursor,
    );

    // Event selector
    let all_events = [
        (ReviewEvent::Comment, SubmitFocus::EventComment),
        (ReviewEvent::Approve, SubmitFocus::EventApprove),
        (
            ReviewEvent::RequestChanges,
            SubmitFocus::EventRequestChanges,
        ),
    ];
    let is_mine = app.is_current_pr_mine();
    let events: Vec<_> = all_events
        .iter()
        .filter(|(ev, _)| !is_mine || *ev != ReviewEvent::Approve)
        .collect();
    let mut event_spans: Vec<Span> = Vec::new();
    for (i, (ev, focus)) in events.iter().enumerate() {
        if i > 0 {
            event_spans.push(Span::raw("   "));
        }
        let is_focused = app.submit_focus() == *focus;
        let is_selected = *ev == app.submit_event();
        let style = if is_focused {
            focused_chip_style(PopupAccent::Action)
        } else if is_selected {
            selected_style(PopupAccent::Action)
        } else {
            dim_style()
        };
        let prefix = selection_marker(is_selected);
        event_spans.push(Span::styled(format!("{prefix}{}", ev.display()), style));
    }
    frame.render_widget(Paragraph::new(Line::from(event_spans)), chunks[2]);

    // Pending comments list
    if count > 0 {
        let max_w = chunks[4].width as usize;
        let sep = "─".repeat(max_w);
        frame.render_widget(Paragraph::new(Span::styled(sep, dim_style())), chunks[3]);

        let comment_style = normal_style();
        let path_style = Style::default().fg(crate::ui::theme::palette().path_accent_fg);
        let reply_style = Style::default().fg(crate::ui::theme::palette().reply_accent_fg);
        let visible = chunks[4].height as usize;
        let items: Vec<ListItem> = pending
            .iter()
            .take(visible)
            .map(|c| {
                if c.in_reply_to.is_some() {
                    let prefix = format!("{} reply", crate::ui::icons::reply_symbol());
                    let body_preview = c.body.lines().next().unwrap_or("");
                    let body_preview = truncate_str(
                        body_preview,
                        max_w.saturating_sub(super::helpers::display_width(&prefix) + 3),
                    );
                    ListItem::new(Line::from(vec![
                        Span::styled(prefix, reply_style),
                        Span::raw("  "),
                        Span::styled(body_preview, comment_style),
                    ]))
                } else {
                    let basename = c.path.rsplit('/').next().unwrap_or(&c.path);
                    let range = match (c.start_line, c.line) {
                        (Some(sl), Some(l)) => format!(":{sl}-{l}"),
                        (None, Some(l)) => format!(":{l}"),
                        _ => String::new(),
                    };
                    let body_preview = c.body.lines().next().unwrap_or("");
                    let body_preview = truncate_str(
                        body_preview,
                        max_w.saturating_sub(
                            super::helpers::display_width(basename)
                                + super::helpers::display_width(&range)
                                + 3,
                        ),
                    );
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("{basename}{range}"), path_style),
                        Span::raw("  "),
                        Span::styled(body_preview, comment_style),
                    ]))
                }
            })
            .collect();
        let list = List::new(items);
        frame.render_widget(list, chunks[4]);
    }
}

/// Rows the comment input gets when the popup is at its smallest.
const COMMENT_INPUT_MIN_H: u16 = 10;
/// Rows the quoted original takes above the input when replying.
const REPLY_SOURCE_H: u16 = 7;
/// Tallest the mention dropdown gets: five candidates plus its border.
const MENTION_POPUP_MAX_H: u16 = 7;

/// How tall the comment popup may grow.
///
/// The mention dropdown is drawn *below* the popup and is silently skipped when
/// it would not fit on screen, so while it is open the popup holds room back.
/// The popup is vertically centred, so a row of growth costs half a row at the
/// bottom — hence twice the dropdown's height. On a short terminal the room is
/// not there to give: the input keeps its floor and the dropdown is the one that
/// degrades, because it degrades visibly and recoverably.
fn comment_popup_max_h(area: Rect, mention_active: bool, floor: u16) -> u16 {
    let available = area.height.saturating_sub(4).max(1);
    if mention_active {
        available
            .min(area.height.saturating_sub(2 * MENTION_POPUP_MAX_H))
            .max(floor.min(available))
    } else {
        available
    }
}

/// Popup height for an input that needs `input_rows` rows, never smaller than
/// the fixed size it used to have.
fn comment_popup_height(area: Rect, input_rows: u16, has_reply: bool, mention_active: bool) -> u16 {
    let reply_h = if has_reply { REPLY_SOURCE_H } else { 0 };
    let floor = if has_reply { 16 } else { 12 };
    let max = comment_popup_max_h(area, mention_active, floor);
    input_rows
        .saturating_add(2)
        .saturating_add(reply_h)
        .clamp(floor.min(max), max)
}

pub(super) fn draw_comment_popup(frame: &mut Frame, app: &App) {
    let target_hint = match app.comment_target() {
        CommentTarget::PrLevel => "PR comment".to_string(),
        CommentTarget::Line {
            path,
            line,
            side,
            start_line,
            ..
        } => {
            let basename = path.rsplit('/').next().unwrap_or(path);
            let s = if side == "LEFT" { "L" } else { "R" };
            if let Some(sl) = start_line {
                format!("{basename}:{sl}-{line}({s})")
            } else {
                format!("{basename}:{line}({s})")
            }
        }
        CommentTarget::File { path } => {
            let basename = path.rsplit('/').next().unwrap_or(path);
            format!("{basename} (file)")
        }
        CommentTarget::Reply { .. } => "Reply".to_string(),
        CommentTarget::None => String::new(),
    };

    let area = app.content_area(frame.area());
    let (popup_w, _) = large_popup_size(area);
    let reply_source = app.reply_source_comment();
    // Capped at what the screen could ever show, so a huge draft does not get
    // wrapped past the point where the answer stops changing.
    let input_rows = text_input::body_height(
        &app.comment_text(),
        large_popup_inner_width(area),
        COMMENT_INPUT_MIN_H,
        area.height,
    );
    let popup_h = comment_popup_height(
        area,
        input_rows,
        reply_source.is_some(),
        app.mention_active(),
    );

    let mode = comment_delivery_mode(app.local_mode(), app.review_mode(), app.comment_target());
    let title = comment_popup_title(mode, &target_hint);
    let preview = app.comment_preview();
    let help = comment_popup_help_line(preview, popup_w, mode);
    let accent = if preview {
        PopupAccent::Info
    } else {
        PopupAccent::Action
    };
    let (popup_area, inner) =
        render_popup_shell_with_area(frame, area, popup_w, popup_h, title, &help, accent);

    let mut input_area = inner;
    if let Some((author, created_at, body)) = reply_source {
        let min_input_h = 4u16;
        if inner.height > min_input_h + 2 {
            let source_h = inner
                .height
                .saturating_sub(min_input_h)
                .clamp(3, REPLY_SOURCE_H);
            let chunks =
                Layout::vertical([Constraint::Length(source_h), Constraint::Min(min_input_h)])
                    .split(inner);

            let source_block = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .title(" Original ")
                .border_style(crate::ui::theme::panel_border(false));
            let source_inner = source_block.inner(chunks[0]);
            frame.render_widget(source_block, chunks[0]);

            let source_lines = format_reply_source_lines(
                author,
                created_at,
                body,
                source_inner.width as usize,
                source_inner.height as usize,
            );
            frame.render_widget(Paragraph::new(source_lines), source_inner);
            input_area = chunks[1];
        }
    }

    let comment_body = app.comment_text();
    if preview {
        let max_w = input_area.width as usize;
        let lines = markdown_to_lines(
            &comment_body,
            fg_markdown_body(),
            None,
            Some((app.syntax_set(), app.theme())),
        );
        let visible: Vec<Line> = lines
            .into_iter()
            .flat_map(|l| wrap_line(l, max_w))
            .take(input_area.height as usize)
            .collect();
        frame.render_widget(Paragraph::new(visible), input_area);
    } else {
        render_text_input(&comment_body, app.comment_cursor(), input_area, frame, true);
    }

    if !app.comment_preview() && app.mention_active() && !app.mention_candidates().is_empty() {
        let candidates = app.mention_candidates();
        let max_visible = 5.min(candidates.len()) as u16;
        let max_w = candidates
            .iter()
            .map(|c| super::helpers::display_width(c) as u16 + 5)
            .max()
            .unwrap_or(20)
            .max(20)
            .min(popup_w);
        let mention_h = max_visible + 2;
        let mention_y = popup_area.y + popup_area.height;
        if mention_y + mention_h <= area.height {
            let mention_area = Rect::new(popup_area.x + 2, mention_y, max_w, mention_h);
            frame.render_widget(Clear, mention_area);

            let block = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(PopupAccent::Info.color()));
            let inner_m = block.inner(mention_area);
            frame.render_widget(block, mention_area);

            let selected = app.mention_index();
            let scroll = selection_scroll_offset(
                app.popup_list_scroll(),
                selected,
                candidates.len(),
                max_visible as usize,
            );
            app.set_popup_list_scroll(scroll);
            let items: Vec<ListItem> = candidates
                .iter()
                .enumerate()
                .skip(scroll)
                .take(max_visible as usize)
                .map(|(i, name)| {
                    let style = if i == selected {
                        focused_chip_style(PopupAccent::Info)
                    } else {
                        Style::default().fg(crate::ui::theme::white())
                    };
                    ListItem::new(Line::from(Span::styled(format!(" @{name} "), style)))
                })
                .collect();
            frame.render_widget(List::new(items), inner_m);
        }
    }
}

fn format_reply_source_lines(
    author: &str,
    created_at: &str,
    body: &str,
    max_width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    if max_width == 0 || max_lines == 0 {
        return Vec::new();
    }

    let header_style = Style::default()
        .fg(fg_comment_header())
        .add_modifier(Modifier::BOLD);
    let body_style = normal_style();

    let header = truncate_str(
        &format!(
            "Original {} {}",
            author_mention(author),
            crate::types::format_datetime(created_at)
        ),
        max_width,
    );

    let mut lines: Vec<Line<'static>> = vec![Line::from(Span::styled(header, header_style))];
    if max_lines == 1 {
        return lines;
    }

    let mut body_lines: Vec<Line<'static>> = if body.is_empty() {
        vec![Line::from(Span::styled(
            "(empty)".to_string(),
            Style::default().fg(crate::ui::theme::dark_gray()),
        ))]
    } else {
        let mut collected = Vec::new();
        for src_line in body.lines() {
            let wrapped = wrap_line(
                Line::from(Span::styled(src_line.to_string(), body_style)),
                max_width,
            );
            if wrapped.is_empty() {
                collected.push(Line::from(Span::styled(String::new(), body_style)));
            } else {
                collected.extend(wrapped);
            }
        }
        collected
    };

    let allowed = max_lines.saturating_sub(1);
    let truncated = body_lines.len() > allowed;
    body_lines.truncate(allowed);
    if truncated
        && !body_lines.is_empty()
        && let Some(last) = body_lines.last_mut()
    {
        let last_text = last
            .spans
            .iter()
            .map(|s| s.content.to_string())
            .collect::<Vec<_>>()
            .join("");
        let truncated_text = truncate_str(&last_text, max_width.saturating_sub(1));
        *last = Line::from(Span::styled(format!("{truncated_text}…"), body_style));
    }

    lines.extend(body_lines);
    lines
}

pub(super) fn draw_commit_selector(frame: &mut Frame, app: &App) {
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

fn commit_review_badge_style(state: crate::types::ReviewerState, selected: bool) -> Style {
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

fn commit_review_badge_spans(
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
fn commit_selector_line(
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

pub(super) fn draw_line_commit_popup(frame: &mut Frame, app: &App) {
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

fn review_summary_help_line(local_mode: bool) -> String {
    if local_mode {
        popup_help(&[
            ("Enter", "copy"),
            ("e", "edit"),
            ("l", "jump"),
            ("d", "delete"),
            ("j/k", "nav"),
            ("Esc", "cancel"),
        ])
    } else {
        popup_help(&[
            ("Enter", "submit"),
            ("e", "edit"),
            ("l", "jump"),
            ("d", "delete"),
            ("j/k", "nav"),
            ("Esc", "cancel"),
        ])
    }
}

pub(super) fn draw_review_summary(frame: &mut Frame, app: &App) {
    let pending = app.pending_review_comments();
    let count = pending.len();
    let selected = app.review_summary_selected();

    let area = app.content_area(frame.area());
    let (popup_w, popup_h) = tall_popup_size(area);

    let local_mode = app.local_mode();

    // Detect blockers
    let has_blocker = !local_mode
        && pending.iter().any(|c| {
            let body = c.body.trim_start().to_lowercase();
            body.starts_with("[blocker]") || body.starts_with("[must]")
        });

    let title = format!(" Review Summary ({count} comments) ");
    let help = review_summary_help_line(local_mode);
    let accent = if has_blocker {
        PopupAccent::Error
    } else {
        PopupAccent::Action
    };
    let inner = render_popup_shell(frame, area, popup_w, popup_h, title, &help, accent);

    if count == 0 {
        let empty = Paragraph::new("No pending comments.")
            .style(dim_style())
            .alignment(ratatui::layout::Alignment::Center);
        frame.render_widget(empty, inner);
        return;
    }

    // Reserve last line for blocker warning if needed
    let warning_height: u16 = if has_blocker { 2 } else { 0 };
    let list_height = inner.height.saturating_sub(warning_height) as usize;
    app.set_popup_list_rows(list_height);

    let max_w = inner.width.saturating_sub(2) as usize;
    let dimmed = dim_style();
    let path_style = Style::default().fg(crate::ui::theme::palette().path_accent_fg);
    let comment_style = Style::default().fg(crate::ui::theme::white());
    let blocker_style = Style::default()
        .fg(crate::ui::theme::red())
        .add_modifier(Modifier::BOLD);
    let nit_style = Style::default().fg(crate::ui::theme::palette().nit_accent_fg);
    let suggestion_style = Style::default().fg(crate::ui::theme::cyan());

    let mut items: Vec<ListItem> = Vec::new();
    let mut item_line_counts: Vec<usize> = Vec::new();

    for (i, c) in pending.iter().enumerate() {
        let is_sel = i == selected;
        let marker = selection_marker(is_sel);

        // Build location string
        let basename = c.path.rsplit('/').next().unwrap_or(&c.path);
        let range = match (c.start_line, c.line) {
            (Some(sl), Some(l)) => format!(":{sl}-{l}"),
            (None, Some(l)) => format!(":{l}"),
            _ => String::new(),
        };
        let location = format!("{marker}{basename}{range}");

        // Detect prefix
        let body_trimmed = c.body.trim_start();
        let (prefix_style, prefix_label) = if body_trimmed.to_lowercase().starts_with("[blocker]") {
            (blocker_style, Some("[blocker]"))
        } else if body_trimmed.to_lowercase().starts_with("[must]") {
            (blocker_style, Some("[must]"))
        } else if body_trimmed.to_lowercase().starts_with("[nit]") {
            (nit_style, Some("[nit]"))
        } else if body_trimmed.to_lowercase().starts_with("[suggestion]") {
            (suggestion_style, Some("[suggestion]"))
        } else {
            (comment_style, None)
        };

        let sel_style = if is_sel {
            selected_style(PopupAccent::Action)
        } else {
            path_style
        };

        let mut lines: Vec<Line> = Vec::new();

        if is_sel {
            // Expanded view: location header + prefix + full body
            lines.push(Line::from(Span::styled(
                truncate_str(&location, max_w),
                sel_style,
            )));
            if let Some(label) = prefix_label {
                lines.push(Line::from(Span::styled(
                    format!("    {label}"),
                    prefix_style,
                )));
            }
            let indent = Span::raw("    ");
            let body_w = max_w.saturating_sub(indent.width()).max(1);
            for md_line in cached_markdown_to_lines(
                &c.body,
                fg_markdown_body(),
                None,
                app.comments_version(),
                Some((app.syntax_set(), app.theme())),
            ) {
                let wrapped_lines = if is_rendered_table_line(&md_line) {
                    vec![md_line]
                } else {
                    wrap_line(md_line, body_w)
                };
                for wrapped in wrapped_lines {
                    let mut spans = vec![indent.clone()];
                    spans.extend(wrapped.spans);
                    lines.push(Line::from(spans));
                }
            }
            if c.body.is_empty() {
                lines.push(Line::from(Span::styled("    (empty)", dimmed)));
            }
            // Blank separator
            lines.push(Line::raw(""));
        } else {
            // Collapsed: single line with location + prefix + first line of body
            let first_line = c.body.lines().next().unwrap_or("");
            let mut spans: Vec<Span> = Vec::new();
            spans.push(Span::styled(format!("{location}  "), path_style));
            if let Some(label) = prefix_label {
                spans.push(Span::styled(format!("{label} "), prefix_style));
            }
            let remaining_w = max_w
                .saturating_sub(super::helpers::display_width(&location) + 2)
                .saturating_sub(
                    prefix_label
                        .map(|l| super::helpers::display_width(l) + 1)
                        .unwrap_or(0),
                );
            spans.push(Span::styled(
                truncate_str(first_line, remaining_w).to_string(),
                dimmed,
            ));
            lines.push(Line::from(spans));
        }

        item_line_counts.push(lines.len());
        items.push(ListItem::new(lines));
    }

    // Compute scroll so selected item is visible
    let mut cumulative: Vec<usize> = Vec::new();
    let mut total_lines: usize = 0;
    for &lc in &item_line_counts {
        cumulative.push(total_lines);
        total_lines += lc;
    }

    let sel_start = cumulative.get(selected).copied().unwrap_or(0);
    let sel_end = sel_start + item_line_counts.get(selected).copied().unwrap_or(0);
    let max_scroll = total_lines.saturating_sub(list_height);
    let mut scroll = app.review_summary_scroll().min(max_scroll);
    if sel_start < scroll {
        scroll = sel_start;
    } else if sel_end > scroll.saturating_add(list_height) {
        scroll = sel_end.saturating_sub(list_height).min(max_scroll);
    }
    app.set_review_summary_scroll(scroll);

    // Render items, skipping lines above scroll
    let list_area = if has_blocker {
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(warning_height),
        )
    } else {
        inner
    };

    let mut skip_lines = scroll;
    let mut visible_items: Vec<ListItem> = Vec::new();
    let mut rendered_lines: usize = 0;
    for (i, item) in items.into_iter().enumerate() {
        let h = item_line_counts[i];
        if skip_lines >= h {
            skip_lines -= h;
            continue;
        }
        if rendered_lines >= list_height {
            break;
        }
        rendered_lines += h;
        visible_items.push(item);
    }
    let list = List::new(visible_items);
    frame.render_widget(list, list_area);

    // Blocker warning
    if has_blocker {
        let warning_area = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(warning_height),
            inner.width,
            warning_height,
        );
        let warning = Paragraph::new(Line::from(vec![Span::styled(
            " Warning: blocker comments detected - will default to Request Changes ",
            Style::default()
                .fg(crate::ui::theme::red())
                .add_modifier(Modifier::BOLD),
        )]));
        frame.render_widget(warning, warning_area);
    }
}

fn merge_popup_accent(has_other_author: bool) -> PopupAccent {
    if has_other_author {
        PopupAccent::Error
    } else {
        PopupAccent::Merge
    }
}

pub(crate) fn draw_merge_popup(frame: &mut Frame, app: &App) {
    let area = app.content_area(frame.area());
    let (popup_w, _) = large_popup_size(area);
    let inner_w = large_popup_inner_width(area);
    let posts_comment = app.merge_posts_comment();
    let merge_body = app.merge_body();
    let body_h = text_input::body_height(&merge_body, inner_w, 3, 8);
    let scope_options = app.merge_popup_scope_options();
    let other_author_warnings = if posts_comment {
        Vec::new()
    } else {
        app.merge_other_author_warnings()
    };
    let wrapped_other_warnings: Vec<Line<'static>> = {
        let total = other_author_warnings.len();
        other_author_warnings
            .into_iter()
            .enumerate()
            .flat_map(|(idx, line)| {
                let style = if idx == 0 {
                    Style::default()
                        .fg(crate::ui::theme::red())
                        .add_modifier(Modifier::BOLD)
                } else if idx + 1 == total {
                    Style::default().fg(crate::ui::theme::yellow())
                } else {
                    normal_style().add_modifier(Modifier::BOLD)
                };
                wrap_line(Line::from(Span::styled(line, style)), inner_w)
            })
            .collect()
    };
    let has_other_author = !wrapped_other_warnings.is_empty();
    let stack_warnings = if posts_comment {
        Vec::new()
    } else {
        app.merge_stack_warnings()
    };
    let other_warning_rows = if has_other_author {
        wrapped_other_warnings.len() as u16 + 1
    } else {
        0
    };
    let scope_rows = u16::from(scope_options.is_some());
    let extra_rows = stack_warnings.len() as u16;
    let method_rows = u16::from(!posts_comment);
    let popup_h = (other_warning_rows + body_h + scope_rows + method_rows + extra_rows + 2)
        .min(area.height.saturating_sub(4));
    let title = app.merge_popup_title();
    let help = merge_popup_help_line_with_stack(
        popup_w,
        posts_comment,
        app.merge_popup_has_stack_toggle(),
    );
    let accent = merge_popup_accent(has_other_author);
    let inner = render_popup_shell(frame, area, popup_w, popup_h, title, &help, accent);

    let mut row_constraints = Vec::new();
    if has_other_author {
        row_constraints.push(Constraint::Length(wrapped_other_warnings.len() as u16));
        row_constraints.push(Constraint::Length(1));
    }
    row_constraints.push(Constraint::Length(body_h));
    if scope_options.is_some() {
        row_constraints.push(Constraint::Length(1));
    }
    if !posts_comment {
        row_constraints.push(Constraint::Length(1));
    }
    for _ in &stack_warnings {
        row_constraints.push(Constraint::Length(1));
    }
    let chunks = Layout::vertical(row_constraints).split(inner);

    let mut row = 0;
    if has_other_author {
        frame.render_widget(Paragraph::new(wrapped_other_warnings), chunks[row]);
        row += 2;
    }

    let show_body_cursor = app.merge_focus() == MergeFocus::Body;
    render_text_input(
        &merge_body,
        app.merge_body_cursor(),
        chunks[row],
        frame,
        show_body_cursor,
    );
    row += 1;

    if posts_comment {
        return;
    }

    if let Some((single_label, stack_label, merge_stack)) = scope_options {
        let scopes = [
            (single_label, !merge_stack, MergeFocus::ScopeSingle),
            (stack_label, merge_stack, MergeFocus::ScopeStack),
        ];
        let mut scope_spans: Vec<Span> = Vec::new();
        for (i, (label, is_selected, focus)) in scopes.into_iter().enumerate() {
            if i > 0 {
                scope_spans.push(Span::raw("   "));
            }
            let is_focused = app.merge_focus() == focus;
            let style = if is_focused {
                focused_chip_style(accent)
            } else if is_selected {
                selected_style(accent)
            } else {
                dim_style()
            };
            let prefix = selection_marker(is_selected);
            scope_spans.push(Span::styled(format!("{prefix}{label}"), style));
        }
        frame.render_widget(Paragraph::new(Line::from(scope_spans)), chunks[row]);
        row += 1;
    }

    let methods = [
        (MergeMethod::Squash, MergeFocus::MethodSquash),
        (MergeMethod::Merge, MergeFocus::MethodMerge),
        (MergeMethod::Rebase, MergeFocus::MethodRebase),
    ];
    let mut method_spans: Vec<Span> = Vec::new();
    for (i, (method, focus)) in methods.iter().enumerate() {
        if i > 0 {
            method_spans.push(Span::raw("   "));
        }
        let is_focused = app.merge_focus() == *focus;
        let is_selected = *method == app.merge_method();
        let style = if is_focused {
            focused_chip_style(accent)
        } else if is_selected {
            selected_style(accent)
        } else {
            dim_style()
        };
        let prefix = selection_marker(is_selected);
        method_spans.push(Span::styled(format!("{prefix}{}", method.display()), style));
    }
    frame.render_widget(Paragraph::new(Line::from(method_spans)), chunks[row]);
    row += 1;

    for (i, warning) in stack_warnings.into_iter().enumerate() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                warning,
                Style::default()
                    .fg(crate::ui::theme::yellow())
                    .add_modifier(Modifier::BOLD),
            ))),
            chunks[row + i],
        );
    }
}

pub(super) fn draw_url_selector(frame: &mut Frame, app: &App) {
    let urls = app.url_selector_urls();
    let selected = app.url_selector_index();
    let visible_indices = app.url_selector_visible_indices();
    let area = app.content_area(frame.area());

    let label_column_max_width = urls
        .iter()
        .map(|item| super::helpers::display_width(url_selector_display_label(item)))
        .max()
        .unwrap_or(0)
        .min(24);
    let max_value_width = visible_indices
        .iter()
        .filter_map(|index| urls.get(*index))
        .map(|item| super::helpers::display_width(url_selector_display_value(&item.display_value)))
        .max()
        .unwrap_or(0);
    let content_width = 2 + label_column_max_width + 4 + max_value_width;
    let help = if app.url_selector_searching() {
        popup_help(&[
            ("↑/↓", "move"),
            ("Tab", "list"),
            ("Enter", "open"),
            ("Esc", "close"),
        ])
    } else {
        popup_help(&[
            ("j/k", "move"),
            ("/", "search"),
            ("Enter", "open"),
            ("Esc", "close"),
        ])
    };
    let title = format!(" Open URL · {}/{} ", visible_indices.len(), urls.len());
    let popup_w = url_selector_popup_width(
        area.width,
        content_width.max(super::helpers::display_width("No matching URLs")),
        super::helpers::display_width(&help),
        super::helpers::display_width(&title),
    );
    let visible_rows = visible_indices.len().max(1) as u16;
    let popup_h = (visible_rows + 3).min(area.height.saturating_sub(4)).max(5);
    let accent = PopupAccent::Info;
    let (popup_area, inner) =
        render_popup_shell_with_area(frame, area, popup_w, popup_h, title, &help, accent);
    if inner.height == 0 {
        return;
    }

    let body_area = url_selector_body_area(inner);
    let search_area = Rect::new(body_area.x, body_area.y, body_area.width, 1);
    let search_line = if app.url_selector_search().is_empty() && !app.url_selector_searching() {
        Line::from(vec![
            search_prompt_span(),
            Span::styled("type to filter", dim_style()),
        ])
    } else {
        let cursor = app
            .url_selector_searching()
            .then(|| app.url_selector_search().chars().count());
        let mut spans = vec![search_prompt_span()];
        spans.extend(input_spans(app.url_selector_search(), cursor));
        Line::from(spans)
    };
    let search_style = if app.url_selector_searching() {
        Style::default().bg(cursor_bg())
    } else {
        Style::default()
    };
    frame.render_widget(Paragraph::new(search_line).style(search_style), search_area);

    let list_area = Rect::new(
        body_area.x,
        body_area.y + 1,
        body_area.width,
        body_area.height.saturating_sub(1),
    );
    if visible_indices.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled("No matching URLs", dim_style()))),
            list_area,
        );
        return;
    }

    let row_width = list_area.width as usize;
    let label_column_width = label_column_max_width.min(row_width.saturating_sub(2 + 4 + 12));
    let items: Vec<ListItem> = visible_indices
        .iter()
        .enumerate()
        .filter_map(|(visible_index, index)| {
            let item = urls.get(*index)?;
            let is_selected = visible_index == selected;
            let marker_style = if is_selected {
                selected_style(accent).bg(cursor_bg())
            } else {
                dim_style()
            };
            let row_style = if is_selected {
                Style::default()
                    .bg(cursor_bg())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let mut spans = vec![Span::styled(selection_marker(is_selected), marker_style)];
            let display_label = url_selector_display_label(item);
            let value = url_selector_display_value(&item.display_value);
            let (label, label_padding) = url_selector_label_cell(display_label, label_column_width);
            let value_width = row_width.saturating_sub(2 + label_column_width + 4);
            let value = truncate_url_middle(value, value_width);
            let label_style = if is_selected {
                selected_style(accent).bg(cursor_bg())
            } else {
                normal_style().add_modifier(Modifier::BOLD)
            };
            let separator_style = if is_selected {
                dim_style().bg(cursor_bg())
            } else {
                dim_style()
            };
            let value_style = if is_selected {
                Style::default()
                    .fg(crate::ui::theme::link())
                    .bg(cursor_bg())
            } else {
                Style::default().fg(crate::ui::theme::link())
            };
            spans.push(Span::styled(label, label_style));
            if label_padding > 0 {
                spans.push(Span::raw(" ".repeat(label_padding)));
            }
            spans.push(Span::styled("  │ ", separator_style));
            spans.push(Span::styled(value, value_style));
            Some(ListItem::new(Line::from(spans)).style(row_style))
        })
        .collect();

    let visible_height = list_area.height as usize;
    let scroll = selection_scroll_offset(
        app.popup_list_scroll(),
        selected,
        items.len(),
        visible_height,
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(visible_height);
    for (row_offset, &item_index) in visible_indices
        .iter()
        .skip(scroll)
        .take(visible_height)
        .enumerate()
    {
        app.register_url_selector_row(
            Rect::new(
                list_area.x,
                list_area.y + row_offset as u16,
                list_area.width,
                1,
            ),
            item_index,
        );
    }
    let total = items.len();
    let visible_items: Vec<ListItem> = items
        .into_iter()
        .skip(scroll)
        .take(visible_height)
        .collect();
    let list = List::new(visible_items);
    frame.render_widget(list, list_area);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        total,
        visible_height,
        scroll,
        true,
    );
}

fn url_selector_display_value(value: &str) -> &str {
    value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
        .unwrap_or(value)
}

fn url_selector_display_label(item: &crate::app::UrlSelectorItem) -> &str {
    if item.label == item.display_value {
        "URL"
    } else {
        &item.label
    }
}

fn url_selector_popup_width(
    area_width: u16,
    content_width: usize,
    help_width: usize,
    title_width: usize,
) -> u16 {
    let right_padding = usize::from(URL_SELECTOR_RIGHT_PADDING);
    let inner_width = content_width
        .saturating_add(right_padding)
        .max(help_width)
        .max(title_width);
    (inner_width.saturating_add(2).min(u16::MAX as usize) as u16).min(area_width.saturating_sub(2))
}

fn url_selector_body_area(inner: Rect) -> Rect {
    let right_padding = URL_SELECTOR_RIGHT_PADDING.min(inner.width);
    Rect::new(
        inner.x,
        inner.y,
        inner.width.saturating_sub(right_padding),
        inner.height,
    )
}

fn url_selector_label_cell(label: &str, column_width: usize) -> (String, usize) {
    let label = truncate_str(label, column_width);
    let padding = column_width.saturating_sub(super::helpers::display_width(&label));
    (label, padding)
}

fn truncate_url_middle(value: &str, max_width: usize) -> String {
    use unicode_width::UnicodeWidthChar;

    if super::helpers::display_width(value) <= max_width {
        return value.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }

    let remaining = max_width - 1;
    let leading_width = remaining.div_ceil(2);
    let trailing_width = remaining / 2;
    let mut leading = String::new();
    let mut width = 0;
    for character in value.chars() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > leading_width {
            break;
        }
        leading.push(character);
        width += character_width;
    }

    let mut trailing = String::new();
    let mut width = 0;
    for character in value.chars().rev() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > trailing_width {
            break;
        }
        trailing.insert(0, character);
        width += character_width;
    }

    format!("{leading}…{trailing}")
}

pub(super) fn draw_definition_selector(frame: &mut Frame, app: &App) {
    let items = app.definition_selector_items();
    let selected = app.definition_selector_index();
    let area = app.content_area(frame.area());

    let has_workspace = items
        .iter()
        .any(|item| matches!(item.target, crate::app::DefinitionTarget::Workspace { .. }));
    let rows: Vec<String> = items
        .iter()
        .map(|item| {
            let scope = match item.target {
                crate::app::DefinitionTarget::Workspace { .. } => " [repo]",
                crate::app::DefinitionTarget::Diff(_) => "",
            };
            format!(
                "{} {}  {}:{}{}",
                item.kind, item.symbol, item.path, item.new_line, scope
            )
        })
        .collect();
    let selected_item = items.get(selected);
    let preview = selected_item
        .map(|item| app.definition_code_preview(item, 5))
        .unwrap_or_default();

    let max_entry_len = rows
        .iter()
        .map(|row| super::helpers::display_width(row))
        .chain(preview.iter().map(|line| {
            super::helpers::display_width(&line.prefix())
                + super::helpers::display_width(&line.content)
        }))
        .max()
        .unwrap_or(20);
    let popup_w = (max_entry_len as u16 + 6)
        .max(44)
        .min(area.width.saturating_sub(4));
    let preview_target_h = (preview.len() as u16 + 2).clamp(5, 13);
    let popup_h = (rows.len().min(6) as u16 + preview_target_h + 2)
        .min(area.height.saturating_sub(4))
        .max(4);
    let enter_label = if has_workspace { "jump/open" } else { "jump" };
    let help = popup_help(&[("j/k", "move"), ("Enter", enter_label), ("Esc", "close")]);
    let accent = PopupAccent::Info;
    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        popup_w,
        popup_h,
        " Go to Definition ",
        &help,
        accent,
    );

    let (list_area, preview_area) = related_selector_areas(inner, rows.len());
    let max_w = list_area.width.saturating_sub(2) as usize;
    let list_items: Vec<ListItem> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let is_sel = i == selected;
            let marker = selection_marker(is_sel);
            let display = format!("{marker}{}", truncate_str(row, max_w.saturating_sub(2)));
            let style = if is_sel {
                selected_style(accent)
            } else {
                normal_style()
            };
            let item = ListItem::new(Line::from(Span::styled(display, style)));
            if is_sel {
                item.style(Style::default().bg(crate::ui::theme::selected_row_bg()))
            } else {
                item
            }
        })
        .collect();

    let total = list_items.len();
    let visible_height = list_area.height as usize;
    let scroll = selection_scroll_offset(app.popup_list_scroll(), selected, total, visible_height);
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(visible_height);
    let visible_items: Vec<ListItem> = list_items
        .into_iter()
        .skip(scroll)
        .take(visible_height)
        .collect();
    frame.render_widget(List::new(visible_items), list_area);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        total,
        visible_height,
        scroll,
        true,
    );
    draw_related_preview(
        frame,
        app,
        preview_area,
        selected_item.map(|item| item.path.as_str()),
        &preview,
    );
}

pub(super) fn draw_reference_selector(frame: &mut Frame, app: &App) {
    let items = app.reference_selector_items();
    let selected = app.reference_selector_index();
    let area = app.content_area(frame.area());

    let rows: Vec<String> = items
        .iter()
        .map(|item| format!("{}  {}:{}", item.symbol, item.path, item.new_line))
        .collect();
    let selected_item = items.get(selected);
    let preview = selected_item
        .map(|item| app.related_code_preview(item.target, &item.path, item.new_line, 5))
        .unwrap_or_default();

    let max_entry_len = rows
        .iter()
        .map(|row| super::helpers::display_width(row))
        .chain(preview.iter().map(|line| {
            super::helpers::display_width(&line.prefix())
                + super::helpers::display_width(&line.content)
        }))
        .max()
        .unwrap_or(20);
    let popup_w = (max_entry_len as u16 + 6)
        .max(44)
        .min(area.width.saturating_sub(4));
    let preview_target_h = (preview.len() as u16 + 2).clamp(5, 13);
    let popup_h = (rows.len().min(6) as u16 + preview_target_h + 2)
        .min(area.height.saturating_sub(4))
        .max(4);
    let help = popup_help(&[("j/k", "move"), ("Enter", "jump"), ("Esc", "close")]);
    let accent = PopupAccent::Info;
    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        popup_w,
        popup_h,
        " Go to References ",
        &help,
        accent,
    );

    let (list_area, preview_area) = related_selector_areas(inner, rows.len());
    let max_w = list_area.width.saturating_sub(2) as usize;
    let list_items: Vec<ListItem> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let is_sel = i == selected;
            let marker = selection_marker(is_sel);
            let display = format!("{marker}{}", truncate_str(row, max_w.saturating_sub(2)));
            let style = if is_sel {
                selected_style(accent)
            } else {
                normal_style()
            };
            let item = ListItem::new(Line::from(Span::styled(display, style)));
            if is_sel {
                item.style(Style::default().bg(crate::ui::theme::selected_row_bg()))
            } else {
                item
            }
        })
        .collect();

    let total = list_items.len();
    let visible_height = list_area.height as usize;
    let scroll = selection_scroll_offset(app.popup_list_scroll(), selected, total, visible_height);
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(visible_height);
    let visible_items: Vec<ListItem> = list_items
        .into_iter()
        .skip(scroll)
        .take(visible_height)
        .collect();
    frame.render_widget(List::new(visible_items), list_area);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        total,
        visible_height,
        scroll,
        true,
    );
    draw_related_preview(
        frame,
        app,
        preview_area,
        selected_item.map(|item| item.path.as_str()),
        &preview,
    );
}

fn related_selector_areas(inner: Rect, item_count: usize) -> (Rect, Rect) {
    if inner.height < 4 {
        return (inner, Rect::default());
    }
    let list_height = (item_count as u16).clamp(1, 6);
    let areas =
        Layout::vertical([Constraint::Length(list_height), Constraint::Min(3)]).split(inner);
    (areas[0], areas[1])
}

fn draw_related_preview(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    path: Option<&str>,
    lines: &[crate::app::PreviewCodeLine],
) {
    if area.is_empty() {
        return;
    }
    let title = path
        .map(|p| format!(" Context · {p} "))
        .unwrap_or_else(|| " Context ".to_string());
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(fg_panel_separator()))
        .title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let syntax = path.map(|p| find_syntax(p, app.syntax_set()));
    let max_w = inner.width as usize;

    let visible = lines.iter().take(inner.height as usize).map(|line| {
        let bg = if line.is_target {
            Some(cursor_bg())
        } else {
            match line.sign {
                '+' => Some(bg_added()),
                '-' => Some(bg_removed()),
                _ => None,
            }
        };
        let prefix = line.prefix();
        let prefix_w = super::helpers::display_width(&prefix);
        let prefix_fg = if line.is_target {
            crate::ui::theme::yellow()
        } else {
            match line.sign {
                '+' => crate::ui::theme::green(),
                '-' => crate::ui::theme::red(),
                _ => fg_line_number(),
            }
        };
        let prefix_style = match bg {
            Some(bg) => Style::default().fg(prefix_fg).bg(bg),
            None => Style::default().fg(prefix_fg),
        };
        let code_budget = max_w.saturating_sub(prefix_w);
        let code_text = truncate_str(&line.content, code_budget);
        let mut spans = vec![Span::styled(prefix, prefix_style)];
        if let Some(syn) = syntax {
            spans.extend(highlight_content(&code_text, syn, app, bg));
        } else {
            let code_fg = if line.is_target {
                crate::ui::theme::white()
            } else {
                fg_line_number()
            };
            let code_style = match bg {
                Some(bg) => Style::default().fg(code_fg).bg(bg),
                None => Style::default().fg(code_fg),
            };
            spans.push(Span::styled(code_text, code_style));
        }
        let rendered = Line::from(spans);
        if let Some(bg) = bg {
            rendered.style(Style::default().bg(bg))
        } else {
            rendered
        }
    });
    frame.render_widget(Paragraph::new(Text::from_iter(visible)), inner);
}

fn symbol_outline_search_line(app: &App) -> Line<'static> {
    let mut spans = vec![crate::ui::popup::search_prompt_span()];
    spans.extend(crate::ui::popup::input_spans(
        app.symbol_outline_search_query(),
        Some(app.symbol_outline_search_cursor()),
    ));
    Line::from(spans)
}

/// Splits `text` around the first occurrence of `name` so callers can
/// highlight the symbol name in place instead of repeating it separately.
/// `name` is always a substring of `text` here: `signature` is the trimmed
/// diff line `name` was parsed out of. The `None` arm only guards against
/// that invariant breaking.
fn signature_spans(text: String, name: &str, base: Style, emphasis: Style) -> Vec<Span<'static>> {
    match text.find(name) {
        Some(at) => {
            let (pre, rest) = text.split_at(at);
            let (matched, post) = rest.split_at(name.len());
            vec![
                Span::styled(pre.to_string(), base),
                Span::styled(matched.to_string(), emphasis),
                Span::styled(post.to_string(), base),
            ]
        }
        None => vec![Span::styled(text, base)],
    }
}

pub(super) fn draw_symbol_outline(frame: &mut Frame, app: &App) {
    let items = app.symbol_outline_items();
    let matching = app.symbol_outline_matching_indices();
    let selected = app.symbol_outline_index();
    let area = app.content_area(frame.area());
    let accent = PopupAccent::Info;
    let (ceiling_w, max_h) = large_popup_size(area);
    let ceiling_content_width = ceiling_w.saturating_sub(6) as usize;

    let mut file_counts = std::collections::HashMap::<usize, usize>::new();
    for &item_index in &matching {
        let item = &items[item_index];
        *file_counts.entry(item.file_index).or_default() += 1;
    }

    // Fixed column widths so the reference/line metadata lines up down the
    // whole list instead of drifting with each row's signature length.
    let fan_in_col_width = matching
        .iter()
        .filter_map(|&i| {
            let fan_in = items[i].fan_in;
            (fan_in > 0).then(|| super::helpers::display_width(&format!("refs {fan_in}")))
        })
        .max()
        .unwrap_or(0);
    let line_col_width = matching
        .iter()
        .map(|&i| super::helpers::display_width(&format!("L{}", items[i].new_line)))
        .max()
        .unwrap_or(0);
    // Indent symbol rows a step past their file header so the header reads
    // as a group label instead of just another row in the same list.
    const SYMBOL_INDENT: &str = "  ";
    let marker_width = super::helpers::display_width(SYMBOL_INDENT)
        + super::helpers::display_width(selection_marker(false));

    // Caps how much of the ceiling the signature text itself may claim (the
    // refs/line badges get their own space regardless of this); this only
    // bounds truncation, not where the badges end up landing.
    let sig_col_ceiling = ceiling_content_width
        .saturating_sub(marker_width)
        .saturating_sub(fan_in_col_width)
        .saturating_sub(line_col_width)
        .saturating_sub(6);
    let sig_budget = matching
        .iter()
        .map(|&i| super::helpers::display_width(&items[i].signature))
        .max()
        .unwrap_or(0)
        .min(sig_col_ceiling);
    let symbol_row_width = marker_width + sig_budget + 6 + fan_in_col_width + line_col_width;
    let header_natural_width = file_counts
        .keys()
        .map(|&file_index| {
            let path = app
                .diff_files()
                .get(file_index)
                .map(|file| file.path.as_str())
                .unwrap_or("<unknown>");
            let count = file_counts[&file_index];
            let count_label = format!("{count} symbol{}", if count == 1 { "" } else { "s" });
            2 + super::helpers::display_width(path)
                + super::helpers::display_width(&format!("  · {count_label}"))
        })
        .max()
        .unwrap_or(0);
    let title = " Symbol Outline · Refs ";
    let help = popup_help(&[
        ("/", "search"),
        ("j/k", "move"),
        ("Enter", "jump"),
        ("Esc", "close"),
    ]);
    // The title and footer legend are fixed strings that don't shrink with
    // the data, so they set a floor under the content-driven width below.
    let chrome_floor = super::helpers::display_width(&help)
        .max(super::helpers::display_width(title))
        .max(30);
    let content_width = symbol_row_width.max(header_natural_width).clamp(
        chrome_floor.min(ceiling_content_width),
        ceiling_content_width,
    );
    let max_w = (content_width as u16).saturating_add(6);

    // One row per symbol: `signature` already carries the kind and name (it's
    // the trimmed source line they were parsed from), so showing them again
    // ahead of it would just repeat the same words.
    let mut rows: Vec<(Option<usize>, Line<'static>)> = Vec::new();
    let selected_row_style = normal_style().bg(cursor_bg()).add_modifier(Modifier::BOLD);
    let mut last_file = None;
    for (index, &item_index) in matching.iter().enumerate() {
        let item = &items[item_index];
        if last_file != Some(item.file_index) {
            if last_file.is_some() {
                rows.push((None, Line::from("")));
            }
            let path = app
                .diff_files()
                .get(item.file_index)
                .map(|file| file.path.as_str())
                .unwrap_or("<unknown>");
            let count = file_counts[&item.file_index];
            let count_label = format!("{count} symbol{}", if count == 1 { "" } else { "s" });
            let path = truncate_str(
                path,
                content_width.saturating_sub(super::helpers::display_width(&count_label) + 6),
            );
            rows.push((
                None,
                Line::from(vec![
                    Span::styled(
                        format!("{} ", crate::ui::icons::group_chevron(false)),
                        Style::default().fg(crate::ui::theme::cyan()),
                    ),
                    Span::styled(
                        path,
                        Style::default()
                            .fg(crate::ui::theme::white())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("  · {count_label}"), dim_style()),
                ]),
            ));
            last_file = Some(item.file_index);
        }

        let is_selected = index == selected;
        let marker = format!("{SYMBOL_INDENT}{}", selection_marker(is_selected));
        let truncated = truncate_str(&item.signature, sig_budget);
        // Pad out to the popup's actual content width, not just sig_budget, so
        // the dim refs/line badges stay flush against the right edge instead
        // of drifting inward whenever a file header widens the popup.
        let metadata_width = 3 + fan_in_col_width + 3 + line_col_width;
        let sig_pad = " ".repeat(
            content_width
                .saturating_sub(marker_width)
                .saturating_sub(super::helpers::display_width(&truncated))
                .saturating_sub(metadata_width),
        );
        let fan_in_field = if item.fan_in > 0 {
            format!("{:<fan_in_col_width$}", format!("refs {}", item.fan_in))
        } else {
            " ".repeat(fan_in_col_width)
        };
        let line_field = format!("{:<line_col_width$}", format!("L{}", item.new_line));

        let line = if is_selected {
            Line::from(Span::styled(
                format!("{marker}{truncated}{sig_pad}   {fan_in_field}   {line_field}"),
                selected_row_style,
            ))
        } else {
            let fan_in_style = if item.fan_in == 0 {
                dim_style()
            } else {
                Style::default()
                    .fg(crate::ui::theme::yellow())
                    .add_modifier(Modifier::BOLD)
            };
            let mut spans = vec![Span::raw(marker)];
            spans.extend(signature_spans(
                truncated,
                &item.name,
                normal_style(),
                Style::default()
                    .fg(crate::ui::theme::white())
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::raw(format!("{sig_pad}   ")));
            spans.push(Span::styled(fan_in_field, fan_in_style));
            spans.push(Span::raw("   "));
            spans.push(Span::styled(line_field, dim_style()));
            Line::from(spans)
        };
        rows.push((Some(index), line));
    }

    let search_active = app.symbol_outline_search_editing();
    let popup_h = (rows.len() as u16 + 4 + u16::from(search_active))
        .min(max_h)
        .max(6);
    let outer_inner = render_popup_shell(frame, area, max_w, popup_h, title, &help, accent);

    let list_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(" Symbols ")
        .border_style(discussion_panel_border_style(true));
    let list_inner = list_block.inner(outer_inner);
    frame.render_widget(list_block, outer_inner);

    let list_area = if search_active {
        let chunks =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(list_inner);
        frame.render_widget(Paragraph::new(symbol_outline_search_line(app)), chunks[0]);
        chunks[1]
    } else {
        list_inner
    };
    let selected_row = rows
        .iter()
        .position(|(item_index, _)| *item_index == Some(selected))
        .unwrap_or(0);
    let visible_height = list_area.height as usize;
    let scroll = selection_scroll_offset(
        app.popup_list_scroll(),
        selected_row,
        rows.len(),
        visible_height,
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(visible_height);
    let total_rows = rows.len();
    let visible_items = rows
        .into_iter()
        .skip(scroll)
        .take(visible_height)
        .map(|(_, line)| ListItem::new(line))
        .collect::<Vec<_>>();

    frame.render_widget(List::new(visible_items), list_area);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        outer_inner,
        total_rows,
        visible_height,
        scroll,
        true,
    );
}

pub(super) fn draw_reaction_selector(frame: &mut Frame, app: &App) {
    const REACTIONS: &[(&str, &str)] = &[
        ("\u{1f44d}", "+1"),
        ("\u{1f44e}", "-1"),
        ("\u{1f604}", "laugh"),
        ("\u{1f389}", "hooray"),
        ("\u{1f615}", "confused"),
        ("\u{2764}\u{fe0f}", "heart"),
        ("\u{1f680}", "rocket"),
        ("\u{1f440}", "eyes"),
    ];

    let selected = app.reaction_selector_index();
    let area = app.content_area(frame.area());

    let help = popup_help(&[("j/k", "move"), ("Enter", "add"), ("Esc", "close")]);
    let popup_w: u16 = 22u16
        .max(super::helpers::display_width(&help) as u16 + 2)
        .min(area.width.saturating_sub(4).max(1));
    let popup_h = (REACTIONS.len() as u16 + 2).min(area.height.saturating_sub(4).max(3));
    let accent = PopupAccent::Action;
    let (popup_area, inner) =
        render_popup_shell_with_area(frame, area, popup_w, popup_h, " Reaction ", &help, accent);

    let items: Vec<ListItem> = REACTIONS
        .iter()
        .enumerate()
        .map(|(i, (emoji, name))| {
            let is_sel = i == selected;
            let marker = selection_marker(is_sel);
            let display = format!("{marker}{emoji}  {name}");
            let style = if is_sel {
                selected_style(accent)
            } else {
                normal_style()
            };
            let item = ListItem::new(Line::from(Span::styled(display, style)));
            if is_sel {
                item.style(Style::default().bg(crate::ui::theme::selected_row_bg()))
            } else {
                item
            }
        })
        .collect();

    let visible_height = inner.height as usize;
    let scroll = selection_scroll_offset(
        app.popup_list_scroll(),
        selected,
        items.len(),
        visible_height,
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(visible_height);
    let total = items.len();
    let list = List::new(items.into_iter().skip(scroll).take(visible_height));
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

fn annotations_for_check<'a>(
    ci_map: &'a crate::pipeline::ci::CiAnnotationMap,
    check_name: &str,
) -> Vec<&'a crate::pipeline::ci::CiAnnotation> {
    use crate::pipeline::ci::AnnotationLevel;
    let mut result: Vec<_> = ci_map
        .values()
        .flat_map(|v| v.iter())
        .filter(|a| a.check_name == check_name)
        .collect();
    result.sort_by(|a, b| {
        let severity = |level: &AnnotationLevel| match level {
            AnnotationLevel::Failure => 0,
            AnnotationLevel::Warning => 1,
            AnnotationLevel::Notice => 2,
        };
        severity(&a.level)
            .cmp(&severity(&b.level))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.start_line.cmp(&b.start_line))
    });
    result
}

fn ci_completion_duration(check_runs: &[crate::types::CheckRun]) -> Option<String> {
    use crate::types::ChecksState;

    if check_runs.is_empty()
        || check_runs.iter().any(|run| {
            run.state == ChecksState::Pending
                || run.started_at.is_none()
                || run.completed_at.is_none()
        })
    {
        return None;
    }

    let first_started = check_runs
        .iter()
        .filter_map(|run| run.started_at.as_deref())
        .min()?;
    let last_completed = check_runs
        .iter()
        .filter_map(|run| run.completed_at.as_deref())
        .max()?;
    let duration = super::helpers::format_duration(first_started, last_completed);
    (!duration.is_empty()).then_some(duration)
}

fn ci_popup_title(check_runs: &[crate::types::CheckRun]) -> String {
    if check_runs.is_empty() {
        return " CI Checks ".to_string();
    }

    let passed = check_runs
        .iter()
        .filter(|run| run.state == crate::types::ChecksState::Success)
        .count();
    let total = check_runs.len();
    if let Some(duration) = ci_completion_duration(check_runs) {
        format!(" CI Checks ({passed}/{total} passed · {duration}) ")
    } else {
        format!(" CI Checks ({passed}/{total} passed) ")
    }
}

fn ci_run_duration(run: &crate::types::CheckRun, now: i64) -> String {
    match (&run.started_at, &run.completed_at) {
        (Some(start), Some(completed)) => super::helpers::format_duration(start, completed),
        (Some(start), None) if run.is_running() => {
            let elapsed = super::helpers::format_duration_until(start, now);
            if elapsed.is_empty() {
                "-".to_string()
            } else {
                format!("{elapsed} (running)")
            }
        }
        _ => "-".to_string(),
    }
}

fn ci_run_summary_line(run: &crate::types::CheckRun, selected: bool) -> Line<'static> {
    let (icon, color) = run.status_icon();
    let duration = ci_run_duration(run, time::OffsetDateTime::now_utc().unix_timestamp());
    let text_style = if selected {
        normal_style().bg(cursor_bg()).add_modifier(Modifier::BOLD)
    } else {
        normal_style()
    };
    let spans = vec![
        Span::styled(selection_marker(selected), text_style),
        Span::styled(format!("{icon} "), Style::default().fg(color)),
        Span::styled(run.name.clone(), text_style),
        Span::styled(format!("  {duration}"), dim_style()),
    ];
    Line::from(spans)
}

fn append_ci_markdown(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    width: usize,
    prefix: &Span<'static>,
    app: &App,
) {
    let content_width = width.saturating_sub(prefix.width()).max(1);
    for markdown_line in cached_markdown_to_lines(
        body,
        fg_markdown_body(),
        None,
        app.comments_version(),
        Some((app.syntax_set(), app.theme())),
    ) {
        let wrapped_lines = if is_rendered_table_line(&markdown_line) {
            vec![markdown_line]
        } else {
            wrap_line(markdown_line, content_width)
        };
        for wrapped in wrapped_lines {
            let mut spans = vec![prefix.clone()];
            spans.extend(wrapped.spans);
            lines.push(Line::from(spans));
        }
    }
}

fn append_ci_plain_text(
    lines: &mut Vec<Line<'static>>,
    body: &str,
    width: usize,
    prefix: &Span<'static>,
    fold: &CiLogFoldState,
    details_url: &str,
    app: &App,
) -> crate::ui::review_view::ci_log::CiLogRender {
    let render = app.get_or_render_ci_log(details_url, body, width, prefix, fold);
    lines.extend(render.lines.iter().cloned());
    crate::ui::review_view::ci_log::CiLogRender {
        lines: Vec::new(),
        meta: render.meta.clone(),
        all_group_ids: render.all_group_ids.clone(),
        smart_expanded: render.smart_expanded.clone(),
        issue_line_indexes: render.issue_line_indexes.clone(),
    }
}

fn ci_detail_lines(
    run: &crate::types::CheckRun,
    annotations: &[&crate::pipeline::ci::CiAnnotation],
    width: usize,
    app: &App,
) -> Vec<Line<'static>> {
    use crate::types::format_datetime;

    let (icon, icon_color) = run.status_icon();
    let duration = ci_run_duration(run, time::OffsetDateTime::now_utc().unix_timestamp());
    let conclusion = if !run.conclusion.is_empty() {
        run.conclusion.to_lowercase().replace('_', " ")
    } else if !run.status.is_empty() {
        run.status.to_lowercase().replace('_', " ")
    } else {
        format!("{:?}", run.state).to_lowercase()
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
        Span::styled(
            run.name.clone(),
            Style::default()
                .fg(crate::ui::theme::white())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  {conclusion}  ·  {duration}"), dim_style()),
    ])];
    if let Some(started) = &run.started_at {
        let finished = run
            .completed_at
            .as_deref()
            .map(format_datetime)
            .unwrap_or_else(|| {
                if run.is_running() {
                    "running".to_string()
                } else {
                    conclusion.clone()
                }
            });
        lines.push(Line::from(Span::styled(
            format!("{} → {finished}", format_datetime(started)),
            dim_style(),
        )));
    }

    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));
    if !run.output_summary.trim().is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Summary",
            Style::default()
                .fg(crate::ui::theme::white())
                .add_modifier(Modifier::BOLD),
        )));
        append_ci_markdown(&mut lines, &run.output_summary, width, &bar, app);
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("Annotations ({})", annotations.len()),
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD),
    )));
    if annotations.is_empty() {
        lines.push(Line::from(Span::styled("No annotations", dim_style())));
    }

    for annotation in annotations {
        let icon = crate::ui::icons::ci_annotation_symbol(&annotation.level);
        let color = match annotation.level {
            crate::pipeline::ci::AnnotationLevel::Failure => crate::ui::theme::red(),
            crate::pipeline::ci::AnnotationLevel::Warning => crate::ui::theme::yellow(),
            crate::pipeline::ci::AnnotationLevel::Notice => crate::ui::theme::blue(),
        };
        let location = if annotation.start_line == annotation.end_line {
            format!("{}:{}", annotation.path, annotation.start_line)
        } else {
            format!(
                "{}:{}-{}",
                annotation.path, annotation.start_line, annotation.end_line
            )
        };
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(format!("{icon} "), Style::default().fg(color)),
            Span::styled(
                location,
                Style::default().fg(crate::ui::theme::palette().path_accent_fg),
            ),
        ]));
        if !annotation.title.trim().is_empty() {
            lines.push(Line::from(vec![
                bar.clone(),
                Span::styled(
                    annotation.title.clone(),
                    Style::default()
                        .fg(crate::ui::theme::white())
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        }
        if !annotation.message.trim().is_empty() {
            append_ci_markdown(&mut lines, &annotation.message, width, &bar, app);
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Logs",
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD),
    )));
    let log_start = lines.len();
    let mut log_meta = Vec::new();
    let mut smart_expanded = std::collections::HashSet::new();
    let mut all_group_ids = std::collections::HashSet::new();
    match app.ci_log_state(&run.details_url) {
        None => lines.push(Line::from(Span::styled(
            "Press L to fetch logs",
            dim_style(),
        ))),
        Some(crate::app::CiLogState::Loading) => {
            lines.push(Line::from(Span::styled(
                format!("{} Loading logs…", app.spinner_frame()),
                dim_style(),
            )));
        }
        Some(crate::app::CiLogState::Loaded(log)) if log.is_empty() => {
            lines.push(Line::from(Span::styled("No log output", dim_style())));
        }
        Some(crate::app::CiLogState::Loaded(log)) => {
            let fold = app.ci_log_fold_state(&run.details_url);
            let rendered =
                append_ci_plain_text(&mut lines, &log, width, &bar, &fold, &run.details_url, app);
            if app.take_ci_log_autoscroll_pending(&run.details_url)
                && let Some(&issue_idx) = rendered.issue_line_indexes.first()
            {
                let abs = log_start + issue_idx;
                app.set_ci_detail_cursor(abs);
                app.request_ci_detail_scroll(abs);
            }
            log_meta = rendered.meta;
            smart_expanded = rendered.smart_expanded;
            all_group_ids = rendered.all_group_ids;
        }
        Some(crate::app::CiLogState::Failed(error)) => {
            lines.push(Line::from(Span::styled(
                format!("Failed: {error} (press L to retry)"),
                Style::default().fg(crate::ui::theme::red()),
            )));
        }
    }

    let mut meta = vec![crate::ui::review_view::ci_log::CiLogLineMeta::default(); log_start];
    meta.extend(log_meta);
    if meta.len() < lines.len() {
        meta.resize(
            lines.len(),
            crate::ui::review_view::ci_log::CiLogLineMeta::default(),
        );
    }
    if let Some(group_id) = app.take_ci_detail_pending_focus_group()
        && let Some(idx) = crate::ui::review_view::ci_log::header_line_for_group(&meta, group_id)
    {
        app.set_ci_detail_cursor(idx);
        app.request_ci_detail_scroll(idx);
    }
    if !lines.is_empty() {
        app.set_ci_detail_cursor(app.ci_detail_cursor().min(lines.len() - 1));
    } else {
        app.set_ci_detail_cursor(0);
    }
    app.set_ci_log_render_meta(meta, smart_expanded, all_group_ids);

    lines
}

#[cfg(test)]
fn comment_list_popup_help_line(resolved_hidden: bool) -> String {
    comment_list_popup_help_line_for_width(u16::MAX, resolved_hidden, true)
}

fn comment_list_popup_help_line_for_width(
    popup_w: u16,
    resolved_hidden: bool,
    selected_is_thread: bool,
) -> String {
    let mut full = vec![
        ("j/k", "move"),
        ("Tab", "pane"),
        ("f", "filter"),
        ("s/S", "sort"),
    ];
    if selected_is_thread {
        full.push(("Enter", "jump"));
    }
    full.push(("y", "copy"));
    if resolved_hidden {
        full.push(("z", "show resolved"));
    }
    full.push(("Esc", "close"));

    let mut compact = vec![
        ("j/k", "move"),
        ("Tab", "pane"),
        ("f", "filter"),
        ("s/S", "sort"),
    ];
    if selected_is_thread {
        compact.push(("Enter", "jump"));
    }
    compact.push(("Esc", "close"));

    fit_popup_help(
        popup_w,
        &[
            &full,
            &compact,
            &[
                ("j/k", "move"),
                ("f", "filter"),
                ("s/S", "sort"),
                ("Esc", "close"),
            ],
            &[("j/k", "move"), ("Esc", "close")],
        ],
    )
}

#[cfg(test)]
fn ci_popup_help_line(has_checks: bool, can_rerun: bool) -> String {
    ci_popup_help_line_for_width(u16::MAX, has_checks, can_rerun)
}

fn ci_popup_help_line_for_width(popup_w: u16, has_checks: bool, can_rerun: bool) -> String {
    if !has_checks {
        return fit_popup_help(popup_w, &[&[("Esc", "close")]]);
    }
    if can_rerun {
        fit_popup_help(
            popup_w,
            &[
                &[
                    ("/", "filter"),
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("a/O/c", "fold"),
                    ("{/}", "group"),
                    ("[/]", "issue"),
                    ("o", "open"),
                    ("r", "rerun"),
                    ("Esc", "close"),
                ],
                &[
                    ("/", "filter"),
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("[/]", "issue"),
                    ("o", "open"),
                    ("r", "rerun"),
                    ("Esc", "close"),
                ],
                &[
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("o", "open"),
                    ("r", "rerun"),
                    ("Esc", "close"),
                ],
                &[("j/k", "move"), ("Esc", "close")],
            ],
        )
    } else {
        fit_popup_help(
            popup_w,
            &[
                &[
                    ("/", "filter"),
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("a/O/c", "fold"),
                    ("{/}", "group"),
                    ("[/]", "issue"),
                    ("o", "open"),
                    ("Esc", "close"),
                ],
                &[
                    ("/", "filter"),
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("[/]", "issue"),
                    ("o", "open"),
                    ("Esc", "close"),
                ],
                &[
                    ("j/k", "move"),
                    ("Tab", "pane"),
                    ("o", "open"),
                    ("Esc", "close"),
                ],
                &[("j/k", "move"), ("Esc", "close")],
            ],
        )
    }
}

fn ci_search_line(app: &App) -> Line<'static> {
    let editing = app.is_ci_search_editing();
    let mut spans = vec![crate::ui::popup::search_prompt_span()];
    spans.extend(crate::ui::popup::input_spans(
        app.ci_search_query(),
        editing.then(|| app.ci_search_cursor()),
    ));
    if !editing {
        spans.push(Span::styled("  (Esc: clear)", dim_style()));
    }
    Line::from(spans)
}

fn author_mention(author: &str) -> String {
    format!("@{}", author.trim_start_matches('@'))
}

pub(super) fn draw_ci_popup(frame: &mut Frame, app: &App) {
    let crate::types::Screen::Review(idx) = app.screen() else {
        return;
    };
    let Some(pr) = app.pull_requests().get(*idx) else {
        return;
    };
    let area = app.content_area(frame.area());
    let (w, h) = large_popup_size(area);

    let total = pr.check_runs.len();
    let visible = app.visible_ci_check_indices();
    let title = ci_popup_title(&pr.check_runs);
    let selected = app.ci_popup_index().min(total.saturating_sub(1));
    let selected_run = pr.check_runs.get(selected);
    let can_rerun = selected_run.is_some_and(|run| {
        run.state == crate::types::ChecksState::Failure
            && run.details_url.contains("/actions/runs/")
    });
    let help = ci_popup_help_line_for_width(w, total > 0, can_rerun);
    let accent = PopupAccent::Info;
    let inner = render_popup_shell(frame, area, w, h, title, &help, accent);
    if total == 0 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled("No CI checks", dim_style()))),
            inner,
        );
        return;
    }

    let panes = discussion_panes(inner);
    let detail_focused = app.discussion_detail_focused() || panes.list.is_none();
    if let Some(area) = panes.list {
        let search_active = app.is_ci_search_editing() || !app.ci_search_query().is_empty();
        let areas = Layout::vertical([
            Constraint::Length(u16::from(search_active)),
            Constraint::Min(0),
        ])
        .split(area);
        if search_active {
            frame.render_widget(Paragraph::new(ci_search_line(app)), areas[0]);
        }
        let lines = visible
            .iter()
            .map(|&index| {
                let run = &pr.check_runs[index];
                ci_run_summary_line(run, index == selected)
            })
            .collect::<Vec<_>>();
        render_discussion_list(
            frame,
            app,
            areas[1],
            " Checks ",
            &lines,
            visible
                .iter()
                .position(|&index| index == selected)
                .unwrap_or(0),
            !detail_focused,
        );
    }

    if visible.is_empty() {
        render_discussion_detail(
            frame,
            panes.detail,
            " Detail ",
            &[Line::from(Span::styled("No matching checks", dim_style()))],
            0,
            detail_focused,
        );
        return;
    }
    let run = &pr.check_runs[selected];
    let annotations = annotations_for_check(app.ci_annotation_map(), &run.name);
    let detail_inner = discussion_panel_inner(panes.detail);
    let mut lines = ci_detail_lines(run, &annotations, detail_inner.width as usize, app);
    let cursor = app.ci_detail_cursor();
    if cursor < lines.len() {
        let line = std::mem::replace(&mut lines[cursor], Line::from(""));
        lines[cursor] = super::helpers::cursor_highlight_line(line);
    }
    app.set_ci_detail_max_scroll(
        selected,
        lines.len().saturating_sub(detail_inner.height as usize),
    );
    render_discussion_detail(
        frame,
        panes.detail,
        " Detail ",
        &lines,
        app.ci_annotation_scroll(),
        detail_focused,
    );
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
