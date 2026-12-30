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

mod columns;
mod conventional;
mod filters;
mod popups;
mod row;
mod splash;

use super::{
    MascotMood, assignee_spans, icons, label_color, mascot_lines_mood, render_half_block_rows,
    reviewer_spans, scrollbar, theme,
};
use columns::*;
use conventional::spans_width;
pub(crate) use conventional::{
    COMMIT_TYPE_COLUMN_MAX, commit_type_style, commit_type_text, parse_conventional_title,
    scope_color, title_subject,
};
pub use conventional::{COMMIT_TYPES, commit_type_color};
use filters::*;
pub(crate) use popups::draw_list_action_popup;
use popups::*;
pub(crate) use row::title_style;
use row::*;
pub(crate) use splash::draw_startup_splash_content;
use splash::*;

#[derive(Clone, Copy)]
struct ListRowContext<'a> {
    pub(super) always_show_labels: &'a [String],
    pub(super) selected: bool,
    pub(super) marked: bool,
    pub(super) is_muted: bool,
    pub(super) show_repo: bool,
    /// Local worktree review: there is no GitHub PR behind the row, so review
    /// state is not just empty, it does not exist.
    pub(super) local_mode: bool,
    pub(super) author_color: Color,
    pub(super) user_colors: Option<&'a HashMap<String, Color>>,
    pub(super) columns: PrListColumns,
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
