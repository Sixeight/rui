use super::*;

pub(super) struct SideRowsView<'a> {
    file: &'a DiffFile,
    file_index: usize,
    syntax: &'a syntect::parsing::SyntaxReference,
    syntax_context: &'a dyn super::syntax::SyntaxContext,
    all_rows: &'a [SideBySideRow],
    hunk_header_rows: &'a [usize],
    diff_idx_map: &'a HashMap<usize, usize>,
    file_highlights: &'a super::syntax::FileHighlights,
    hidden_comment_lines: Option<&'a (HashSet<u64>, HashSet<u64>)>,
    diff_query: &'a str,
    has_search: bool,
    focus_match_idx: Option<usize>,
    focused: bool,
    show_ws: bool,
    scroll: usize,
    cursor: usize,
    h_scroll: usize,
    code_wrap_width: Option<usize>,
    line_length_indicator: Option<usize>,
    selection_anchor: Option<usize>,
    moved_code: &'a MovedCodeMap,
    ribbons: &'a connector::RibbonIndex,
    ribbon_mode: SideRibbonMode,
    smart_lockfile: bool,
}

pub(super) fn render_side_rows(
    frame: &mut Frame,
    view: SideRowsView<'_>,
    content_area: ratatui::layout::Rect,
) -> bool {
    let SideRowsView {
        file,
        file_index,
        syntax,
        syntax_context,
        all_rows,
        hunk_header_rows,
        diff_idx_map,
        file_highlights,
        hidden_comment_lines,
        diff_query,
        has_search,
        focus_match_idx,
        focused,
        show_ws,
        scroll,
        cursor,
        h_scroll,
        code_wrap_width,
        line_length_indicator,
        selection_anchor,
        moved_code,
        ribbons,
        ribbon_mode,
        smart_lockfile,
    } = view;
    let visible_end = scroll + content_area.height as usize;
    let visible_rows = &all_rows[scroll.min(all_rows.len())..visible_end.min(all_rows.len())];

    // Use cached max line number from DiffFile (or compact delta index for smart lockfile view)
    let max_ln = if smart_lockfile {
        file.lock_file_summary.as_ref().map_or(0, |summary| {
            (summary.updates.len() + summary.added.len().max(summary.removed.len())) as u64
        })
    } else {
        file.max_line()
    };
    let ln_width = if max_ln == 0 {
        0
    } else {
        format!("{max_ln}").len() + 1
    };

    // Count search matches in rendered side-by-side rows before scroll position
    let mut match_counter: usize = 0;
    if has_search {
        for row in &all_rows[..scroll.min(all_rows.len())] {
            if row.wrap_offset > 0 {
                continue;
            }
            if is_left_diff_match(&row.left, diff_query) {
                match_counter += 1;
            }
            if is_right_diff_match(&row.right, diff_query) {
                match_counter += 1;
            }
        }
    }

    let mut left_gutter_items: Vec<ListItem> = Vec::new();
    let mut left_gap_items: Vec<ListItem> = Vec::new();
    let mut left_ln_items: Vec<ListItem> = Vec::new();
    let mut left_items: Vec<ListItem> = Vec::new();
    let mut right_gutter_items: Vec<ListItem> = Vec::new();
    let mut right_gap_items: Vec<ListItem> = Vec::new();
    let mut right_ln_items: Vec<ListItem> = Vec::new();
    let mut right_items: Vec<ListItem> = Vec::new();
    let ln_style = Style::default().fg(fg_line_number());
    let connector_w = connector::connector_gutter_width(content_area.width, ribbon_mode);
    let half_w_for_clip = content_area.width.saturating_sub(connector_w) / 2;
    let right_half_w_for_clip = content_area
        .width
        .saturating_sub(connector_w + half_w_for_clip);
    let side_prefix_w = if ln_width > 0 { 2 + ln_width } else { 1 };
    let left_code_w = (half_w_for_clip as usize).saturating_sub(side_prefix_w);
    let right_code_w = (right_half_w_for_clip as usize).saturating_sub(side_prefix_w);
    let mut any_right_overflow = false;

    for (vi, row) in visible_rows.iter().enumerate() {
        let abs_line = scroll + vi;
        let is_cursor_line = focused && abs_line == cursor;
        let left_dl = has_search && is_left_diff_match(&row.left, diff_query);
        let right_dl = has_search && is_right_diff_match(&row.right, diff_query);

        let (left_focused, right_focused) = if row.wrap_offset == 0 {
            let lf = left_dl && focus_match_idx == Some(match_counter);
            if left_dl {
                match_counter += 1;
            }
            let rf = if matches!(
                &row.right,
                SideCell::Context(_) | SideCell::ExpandedContext(_)
            ) {
                lf
            } else {
                right_dl && focus_match_idx == Some(match_counter)
            };
            if right_dl {
                match_counter += 1;
            }
            (lf, rf)
        } else {
            let (lf_idx, rf_idx) = match (left_dl, right_dl) {
                (true, true) => (
                    match_counter.saturating_sub(2),
                    match_counter.saturating_sub(1),
                ),
                (true, false) => (match_counter.saturating_sub(1), match_counter),
                (false, true) => (match_counter, match_counter.saturating_sub(1)),
                (false, false) => (match_counter, match_counter),
            };
            let lf = left_dl && focus_match_idx == Some(lf_idx);
            let rf = if matches!(
                &row.right,
                SideCell::Context(_) | SideCell::ExpandedContext(_)
            ) {
                lf
            } else {
                right_dl && focus_match_idx == Some(rf_idx)
            };
            (lf, rf)
        };

        let left_matches = has_search && side_cell_matches(&row.left, diff_query);
        let right_matches = has_search && side_cell_matches(&row.right, diff_query);

        let left_moved = row
            .left_diff_idx
            .is_some_and(|idx| moved_code.is_moved(file_index, idx));
        let right_moved = row
            .right_diff_idx
            .is_some_and(|idx| moved_code.is_moved(file_index, idx));
        let left_pre = row
            .left_diff_idx
            .and_then(|di| diff_idx_map.get(&di))
            .and_then(|&ai| file_highlights.get(ai))
            .map(|v| v.as_slice());
        let right_pre = row
            .right_diff_idx
            .and_then(|di| diff_idx_map.get(&di))
            .and_then(|&ai| file_highlights.get(ai))
            .map(|v| v.as_slice());
        let mut left_line = side_cell_to_line(
            &row.left,
            syntax,
            syntax_context,
            left_code_w as u16,
            left_moved,
            row.left_importance < LineImportance::Medium,
            row.left_reformat_significant,
            left_pre,
            show_ws,
        );
        let mut right_line = side_cell_to_line(
            &row.right,
            syntax,
            syntax_context,
            right_code_w as u16,
            right_moved,
            row.right_importance < LineImportance::Medium,
            row.right_reformat_significant,
            right_pre,
            show_ws,
        );
        if code_wrap_width.is_none()
            && let Some(limit) = line_length_indicator
        {
            if let Some(content) = side_cell_content(&row.left) {
                left_line = append_line_length_marker(left_line, content, limit);
            }
            if let Some(content) = side_cell_content(&row.right) {
                right_line = append_line_length_marker(right_line, content, limit);
            }
        }
        if left_matches {
            left_line = highlight_search_in_line(left_line, diff_query, left_focused);
        }
        if right_matches {
            right_line = highlight_search_in_line(right_line, diff_query, right_focused);
        }
        let mut left_has_wrap_cont = false;
        let mut right_has_wrap_cont = false;
        if let Some(wrap_w) = code_wrap_width {
            if side_cell_content(&row.left).is_some() {
                let wrapped = wrap_styled_code_line(left_line, wrap_w);
                left_has_wrap_cont = row.wrap_offset > 0 && row.wrap_offset < wrapped.len();
                left_line = wrapped.get(row.wrap_offset).cloned().unwrap_or_default();
            } else if row.wrap_offset > 0 {
                left_line = Line::default();
            }
            if side_cell_content(&row.right).is_some() {
                let wrapped = wrap_styled_code_line(right_line, wrap_w);
                right_has_wrap_cont = row.wrap_offset > 0 && row.wrap_offset < wrapped.len();
                right_line = wrapped.get(row.wrap_offset).cloned().unwrap_or_default();
            } else if row.wrap_offset > 0 {
                right_line = Line::default();
            }
        } else {
            if side_cell_content(&row.left).is_some() {
                let (clipped, overflow) = clip_line_horizontal(left_line, h_scroll, left_code_w);
                left_line = clipped;
                any_right_overflow |= overflow;
            }
            if side_cell_content(&row.right).is_some() {
                let (clipped, overflow) = clip_line_horizontal(right_line, h_scroll, right_code_w);
                right_line = clipped;
                any_right_overflow |= overflow;
            }
        }
        let anchor = selection_anchor;
        let is_selected = focused
            && anchor.is_some_and(|a| {
                let (s, e) = (a.min(cursor), a.max(cursor));
                abs_line >= s && abs_line <= e
            });
        let sel_bg = bg_range_selection();
        if is_selected {
            left_line = selection_highlight_line(left_line, sel_bg);
            right_line = selection_highlight_line(right_line, sel_bg);
        } else if is_cursor_line {
            left_line = cursor_highlight_line(left_line);
            right_line = cursor_highlight_line(right_line);
        }
        let mut left_item = ListItem::new(left_line);
        let mut right_item = ListItem::new(right_line);
        if is_selected {
            left_item = left_item.style(Style::default().bg(sel_bg));
        } else if left_matches {
            let bg = if left_focused {
                crate::ui::theme::search_match_focused_bg()
            } else {
                crate::ui::theme::search_match_bg()
            };
            let bg = if is_cursor_line {
                brighten_color(bg)
            } else {
                bg
            };
            left_item = left_item.style(Style::default().bg(bg));
        } else if is_cursor_line {
            let bg = side_cell_bg(&row.left, left_moved)
                .map(brighten_color)
                .unwrap_or(cursor_bg());
            left_item = left_item.style(Style::default().bg(bg));
        } else if let Some(bg) = side_cell_bg(&row.left, left_moved) {
            left_item = left_item.style(Style::default().bg(bg));
        }
        if is_selected {
            right_item = right_item.style(Style::default().bg(sel_bg));
        } else if right_matches {
            let bg = if right_focused {
                crate::ui::theme::search_match_focused_bg()
            } else {
                crate::ui::theme::search_match_bg()
            };
            let bg = if is_cursor_line {
                brighten_color(bg)
            } else {
                bg
            };
            right_item = right_item.style(Style::default().bg(bg));
        } else if is_cursor_line {
            let bg = side_cell_bg(&row.right, right_moved)
                .map(brighten_color)
                .unwrap_or(cursor_bg());
            right_item = right_item.style(Style::default().bg(bg));
        } else if let Some(bg) = side_cell_bg(&row.right, right_moved) {
            right_item = right_item.style(Style::default().bg(bg));
        }

        // Build line number and gutter items
        let left_is_fold = matches!(&row.left, SideCell::Fold(_));
        let right_is_fold = matches!(&row.right, SideCell::Fold(_));
        let left_is_hunk = matches!(&row.left, SideCell::HunkHeader(_, _, _, _));
        let right_is_hunk = matches!(&row.right, SideCell::HunkHeader(_, _, _, _));
        let left_is_expanded = matches!(&row.left, SideCell::ExpandedContext(_));
        let right_is_expanded = matches!(&row.right, SideCell::ExpandedContext(_));
        let left_marker = if left_moved {
            row.left_diff_idx.and_then(|di| {
                moved_code.partner(file_index, di).map(|partner| {
                    moved_row_marker(all_rows, abs_line, di, row.left_line_no, partner, false)
                })
            })
        } else {
            None
        };
        let right_marker = if right_moved {
            row.right_diff_idx.and_then(|di| {
                moved_code.partner(file_index, di).map(|partner| {
                    moved_row_marker(all_rows, abs_line, di, row.right_line_no, partner, true)
                })
            })
        } else {
            None
        };
        let left_gutter =
            side_cell_gutter_colors(&row.left, left_moved, row.left_importance, left_marker);
        let right_gutter =
            side_cell_gutter_colors(&row.right, right_moved, row.right_importance, right_marker);
        let expanded_bg = crate::ui::theme::expanded_context_bg();
        let expanded_ln_style = Style::default()
            .fg(crate::ui::theme::expanded_context_ln())
            .bg(expanded_bg);

        if ln_width > 0 {
            let left_ln_text = if left_is_hunk {
                "─".repeat(ln_width)
            } else if row.wrap_offset > 0 {
                if left_has_wrap_cont {
                    format!("{:>w$} ", "↪", w = ln_width.saturating_sub(1))
                } else {
                    " ".repeat(ln_width)
                }
            } else if left_is_fold {
                fold_placeholder_gutter(ln_width as u16)
            } else if left_moved {
                if let Some(di) = row.left_diff_idx {
                    if let Some(partner) = moved_code.partner(file_index, di) {
                        if let Some(marker) =
                            moved_line_no_marker(file_index, AnnotatedLineKind::Removed, partner)
                        {
                            format!("{marker:>w$} ", w = ln_width - 1)
                        } else {
                            match row.left_line_no {
                                Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                                None => " ".repeat(ln_width),
                            }
                        }
                    } else {
                        match row.left_line_no {
                            Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                            None => " ".repeat(ln_width),
                        }
                    }
                } else {
                    " ".repeat(ln_width)
                }
            } else {
                match row.left_line_no {
                    Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                    None => " ".repeat(ln_width),
                }
            };
            let right_ln_text = if right_is_hunk {
                "─".repeat(ln_width)
            } else if row.wrap_offset > 0 {
                if right_has_wrap_cont {
                    format!("{:>w$} ", "↪", w = ln_width.saturating_sub(1))
                } else {
                    " ".repeat(ln_width)
                }
            } else if right_is_fold {
                fold_placeholder_gutter(ln_width as u16)
            } else if right_moved {
                if let Some(di) = row.right_diff_idx {
                    if let Some(partner) = moved_code.partner(file_index, di) {
                        if let Some(marker) =
                            moved_line_no_marker(file_index, AnnotatedLineKind::Added, partner)
                        {
                            format!("{marker:>w$} ", w = ln_width - 1)
                        } else {
                            match row.right_line_no {
                                Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                                None => " ".repeat(ln_width),
                            }
                        }
                    } else {
                        match row.right_line_no {
                            Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                            None => " ".repeat(ln_width),
                        }
                    }
                } else {
                    " ".repeat(ln_width)
                }
            } else {
                match row.right_line_no {
                    Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                    None => " ".repeat(ln_width),
                }
            };
            let left_has_hidden_comment = hidden_comment_lines
                .as_ref()
                .is_some_and(|(old_set, _)| row.left_line_no.is_some_and(|l| old_set.contains(&l)));
            let right_has_hidden_comment =
                hidden_comment_lines.as_ref().is_some_and(|(_, new_set)| {
                    row.right_line_no.is_some_and(|l| new_set.contains(&l))
                });
            let left_ln_style = if is_selected {
                Style::default()
                    .fg(super::syntax::fg_ln_cursor())
                    .bg(sel_bg)
            } else if is_cursor_line {
                let bg = left_gutter
                    .map(|(_, bg, _)| brighten_color(bg))
                    .unwrap_or(cursor_bg());
                Style::default().fg(super::syntax::fg_ln_cursor()).bg(bg)
            } else if left_is_hunk {
                Style::default().fg(fg_hunk_sep()).bg(bg_hunk_header())
            } else if let Some((_, bg, _)) = left_gutter {
                Style::default().fg(crate::ui::theme::white()).bg(bg)
            } else if left_has_hidden_comment {
                Style::default()
                    .fg(super::syntax::fg_hidden_comment())
                    .bg(super::syntax::bg_hidden_comment())
            } else if left_is_expanded {
                expanded_ln_style
            } else if left_is_fold {
                Style::default().fg(super::syntax::fg_fold()).bg(bg_fold())
            } else {
                ln_style
            };
            let right_ln_style = if is_selected {
                Style::default()
                    .fg(super::syntax::fg_ln_cursor())
                    .bg(sel_bg)
            } else if is_cursor_line {
                let bg = right_gutter
                    .map(|(_, bg, _)| brighten_color(bg))
                    .unwrap_or(cursor_bg());
                Style::default().fg(super::syntax::fg_ln_cursor()).bg(bg)
            } else if right_is_hunk {
                Style::default().fg(fg_hunk_sep()).bg(bg_hunk_header())
            } else if let Some((_, bg, _)) = right_gutter {
                Style::default().fg(crate::ui::theme::white()).bg(bg)
            } else if right_has_hidden_comment {
                Style::default()
                    .fg(super::syntax::fg_hidden_comment())
                    .bg(super::syntax::bg_hidden_comment())
            } else if right_is_expanded {
                expanded_ln_style
            } else if right_is_fold {
                Style::default().fg(super::syntax::fg_fold()).bg(bg_fold())
            } else {
                ln_style
            };
            let mut left_ln_item =
                ListItem::new(Line::from(Span::styled(left_ln_text, left_ln_style)));
            let mut right_ln_item =
                ListItem::new(Line::from(Span::styled(right_ln_text, right_ln_style)));
            if let Some(bg) = left_ln_style.bg {
                left_ln_item = left_ln_item.style(Style::default().bg(bg));
            }
            if let Some(bg) = right_ln_style.bg {
                right_ln_item = right_ln_item.style(Style::default().bg(bg));
            }
            left_ln_items.push(left_ln_item);
            right_ln_items.push(right_ln_item);
        }

        let make_gutter_pair = |gutter: Option<(Color, Color, &'static str)>,
                                sign_char: &'static str,
                                is_hunk: bool,
                                is_expanded: bool,
                                is_fold: bool|
         -> (ListItem<'static>, ListItem<'static>) {
            if is_selected {
                let (bar_ch, bar_fg, sign_ch) = match gutter {
                    Some((fg, _, ch)) => (ch, fg, sign_char),
                    None if is_hunk => ("─", fg_hunk_sep(), "─"),
                    None => (" ", fg_hunk_sep(), " "),
                };
                (
                    ListItem::new(Span::styled(bar_ch, Style::default().fg(bar_fg).bg(sel_bg))),
                    ListItem::new(Span::styled(
                        sign_ch,
                        Style::default().fg(bar_fg).bg(sel_bg),
                    )),
                )
            } else if is_cursor_line {
                match gutter {
                    Some((fg, bg, ch)) => {
                        let bg = brighten_color(bg);
                        (
                            ListItem::new(Span::styled(ch, Style::default().fg(fg).bg(bg))),
                            ListItem::new(Span::styled(sign_char, Style::default().fg(fg).bg(bg))),
                        )
                    }
                    None if is_hunk => {
                        let style = Style::default().fg(fg_hunk_sep()).bg(cursor_bg());
                        (
                            ListItem::new(Span::styled("─", style)),
                            ListItem::new(Span::styled("─", style)),
                        )
                    }
                    None => {
                        let style = Style::default().bg(cursor_bg());
                        (
                            ListItem::new(Span::styled(" ", style)),
                            ListItem::new(Span::styled(" ", style)),
                        )
                    }
                }
            } else if let Some((fg, bg, ch)) = gutter {
                (
                    ListItem::new(Span::styled(ch, Style::default().fg(fg).bg(bg))),
                    ListItem::new(Span::styled(sign_char, Style::default().fg(fg).bg(bg))),
                )
            } else if is_hunk {
                let style = Style::default().fg(fg_hunk_sep()).bg(bg_hunk_header());
                (
                    ListItem::new(Span::styled("─", style)),
                    ListItem::new(Span::styled("─", style)),
                )
            } else if is_expanded {
                let style = Style::default().bg(expanded_bg);
                (
                    ListItem::new(Span::styled(" ", style)),
                    ListItem::new(Span::styled(" ", style)),
                )
            } else if is_fold {
                let style = Style::default().bg(bg_fold());
                (
                    ListItem::new(Span::styled(" ", style)),
                    ListItem::new(Span::styled(" ", style)),
                )
            } else {
                (ListItem::new(Span::raw(" ")), ListItem::new(Span::raw(" ")))
            }
        };

        let left_sign = if row.wrap_offset == 0 && matches!(row.left, SideCell::Removed(_, _)) {
            "-"
        } else {
            " "
        };
        let right_sign = if row.wrap_offset == 0 && matches!(row.right, SideCell::Added(_, _)) {
            "+"
        } else {
            " "
        };
        let (lg, lgap) = make_gutter_pair(
            left_gutter,
            left_sign,
            left_is_hunk,
            left_is_expanded,
            left_is_fold,
        );
        let (rg, rgap) = make_gutter_pair(
            right_gutter,
            right_sign,
            right_is_hunk,
            right_is_expanded,
            right_is_fold,
        );
        left_gutter_items.push(lg);
        left_gap_items.push(lgap);
        right_gutter_items.push(rg);
        right_gap_items.push(rgap);

        left_items.push(left_item);
        right_items.push(right_item);
    }

    let half_w = content_area.width.saturating_sub(connector_w) / 2;
    let cols = Layout::horizontal([
        Constraint::Length(half_w),
        Constraint::Length(connector_w),
        Constraint::Min(0),
    ])
    .split(content_area);

    // Sticky hunk header: overlay the function name at the top when the header scrolled off
    let top_row_is_hunk_header = visible_rows
        .first()
        .is_some_and(|r| matches!(&r.left, SideCell::HunkHeader(_, _, _, _)));
    let cursor_on_top_row = focused && cursor == scroll;
    let sticky_display_name = (!top_row_is_hunk_header && !cursor_on_top_row)
        .then(|| sticky_hunk_header_indexed(all_rows, hunk_header_rows, scroll))
        .flatten();

    // Render middle connector gutter (lightweight cell connectors or classic divider)
    let sep_area = cols[1];
    connector::render_connector_gutter(sep_area, frame.buffer_mut(), ribbons, scroll, ribbon_mode);

    // Pad gutter and gap items to match
    while left_gutter_items.len() < left_items.len() {
        left_gutter_items.push(ListItem::new(Span::raw(" ")));
        left_gap_items.push(ListItem::new(Span::raw(" ")));
    }
    while right_gutter_items.len() < right_items.len() {
        right_gutter_items.push(ListItem::new(Span::raw(" ")));
        right_gap_items.push(ListItem::new(Span::raw(" ")));
    }

    if ln_width > 0 {
        let ln_w = ln_width as u16;
        let left_sub = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Length(1), // gap between gutter and line numbers
            Constraint::Length(ln_w),
            Constraint::Min(0),
        ])
        .split(cols[0]);
        let right_sub = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Length(1), // gap between gutter and line numbers
            Constraint::Length(ln_w),
            Constraint::Min(0),
        ])
        .split(cols[2]);

        frame.render_widget(List::new(left_gutter_items), left_sub[0]);
        frame.render_widget(List::new(left_gap_items), left_sub[1]);
        frame.render_widget(List::new(left_ln_items), left_sub[2]);
        frame.render_widget(List::new(left_items), left_sub[3]);
        frame.render_widget(List::new(right_gutter_items), right_sub[0]);
        frame.render_widget(List::new(right_gap_items), right_sub[1]);
        frame.render_widget(List::new(right_ln_items), right_sub[2]);
        frame.render_widget(List::new(right_items), right_sub[3]);
    } else {
        let left_sub =
            Layout::horizontal([Constraint::Length(1), Constraint::Min(0)]).split(cols[0]);
        let right_sub =
            Layout::horizontal([Constraint::Length(1), Constraint::Min(0)]).split(cols[2]);

        frame.render_widget(List::new(left_gutter_items), left_sub[0]);
        frame.render_widget(List::new(left_items), left_sub[1]);
        frame.render_widget(List::new(right_gutter_items), right_sub[0]);
        frame.render_widget(List::new(right_items), right_sub[1]);
    }

    if let Some(display_name) = sticky_display_name {
        let sticky_bg = crate::ui::theme::surface_sticky();
        let sticky_line = Line::from(vec![
            Span::styled(
                " ↳ ",
                Style::default().fg(crate::ui::theme::cyan()).bg(sticky_bg),
            ),
            Span::styled(
                display_name.to_string(),
                Style::default()
                    .fg(super::syntax::fg_hunk_func())
                    .bg(sticky_bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        let sticky_style = Style::default().bg(sticky_bg);
        let sticky_area = ratatui::layout::Rect {
            x: content_area.x,
            y: content_area.y,
            width: content_area.width,
            height: 1,
        };
        frame.render_widget(Paragraph::new(sticky_line).style(sticky_style), sticky_area);
    }
    any_right_overflow
}

pub(in super::super) fn draw_side_by_side(
    frame: &mut Frame,
    app: &App,
    area: ratatui::layout::Rect,
) {
    super::markdown::set_mermaid_width(area.width);
    let focused = app.diff_focus() == DiffFocus::DiffContent && !app.agent_terminal_focused();
    let border_style = review_border(focused);

    let files = app.diff_files();
    if app.diff_file_index() >= files.len() {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(border_style);
        frame.render_widget(block, area);
        return;
    }
    let file = &files[app.diff_file_index()];
    let syntax = find_syntax(&file.path, app.syntax_set());
    let file_index = app.diff_file_index();

    // Pipeline Stage 1+2: preprocess + annotate (cached)
    let show_comments = app.show_line_comments();
    let review_mode = app.review_mode();
    let threads_slice: &[CommentThread] = if show_comments {
        app.diff_comments()
            .get(&file.path)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    } else {
        &[]
    };
    let pending_slice: &[PendingReviewComment] = if review_mode {
        app.pending_review_comments()
    } else {
        &[]
    };

    // Build line sets for hidden comment indicators
    let hidden_comment_lines: Option<(HashSet<u64>, HashSet<u64>)> = if !show_comments {
        app.diff_comments().get(&file.path).and_then(|threads| {
            let mut old_lines = HashSet::new();
            let mut new_lines = HashSet::new();
            for t in threads.iter() {
                if let Some(line) = t.line {
                    if t.side == "RIGHT" {
                        new_lines.insert(line);
                    } else {
                        old_lines.insert(line);
                    }
                } else if t.side == "LEFT"
                    && let Some(orig) = t.original_line
                {
                    old_lines.insert(orig);
                }
            }
            if old_lines.is_empty() && new_lines.is_empty() {
                None
            } else {
                Some((old_lines, new_lines))
            }
        })
    } else {
        None
    };

    let render_loading_panel = |frame: &mut Frame| {
        let title_path = display_file_path(file, false);
        let unresolved_comments = unresolved_comment_count_for_file(
            app.diff_comments(),
            &file.path,
            file.previous_path.as_deref(),
            app.hide_resolved_comments(),
        );
        let ci_annotations = ci_annotation_count_for_file(
            app.ci_annotation_map(),
            &file.path,
            file.previous_path.as_deref(),
        );
        let title_line = diff_file_title_line(
            DiffFileTitleMeta {
                path: &title_path,
                viewed: file.viewed,
                added: file.added,
                removed: file.removed,
                status: &file.status,
                unresolved_comments,
                ci_annotations,
                search_label: None,
            },
            area.width.saturating_sub(2) as usize,
        );
        let diff_search_active =
            app.is_diff_search_editing() || !app.diff_search_query().is_empty();
        super::panel::ReviewPanel {
            title: None,
            footer: None,
            border_style,
            header: Some((title_line, Style::default().bg(bg_diff_file_header()))),
            subheader: app_diff_context_bar(app, area.width.saturating_sub(2) as usize)
                .map(|line| (line, Style::default())),
            search: diff_search_active.then(|| diff_search_line(app)),
        }
        .render(frame, area);
    };

    let (annotated, hunk_breadcrumbs) = if app.is_annotation_computing(file_index) {
        render_loading_panel(frame);
        // The global footer reports this non-blocking computation.
        return;
    } else {
        let Some(bundle) = app.get_or_compute_cached_annotation_bundle(file_index) else {
            render_loading_panel(frame);
            return;
        };
        bundle
    };

    let show_ws = app.show_whitespace();
    let file_highlights: Arc<super::syntax::FileHighlights> =
        if let Some(cached) = app.get_cached_file_highlights(file_index) {
            cached
        } else if !focused {
            Arc::new(Vec::new())
        } else {
            let source = app.file_source_for_highlight(&file.path);
            let hl = precompute_file_highlights_with_source(
                &annotated,
                syntax,
                app.syntax_set(),
                app.theme(),
                source.as_deref(),
            );
            let hl = Arc::new(hl);
            app.set_cached_file_highlights(file_index, Arc::clone(&hl));
            hl
        };

    let diff_query = app.diff_search_query().to_lowercase();
    let has_search = !diff_query.is_empty();
    let focus_match_idx = app.diff_search_match_idx();
    let diff_search_active = app.is_diff_search_editing() || has_search;

    let match_count: usize = if has_search {
        annotated
            .lines
            .iter()
            .filter(|al| {
                al.kind != AnnotatedLineKind::HunkHeader
                    && contains_case_insensitive_lower(&al.content, &diff_query)
            })
            .count()
    } else {
        0
    };

    let search_label = if has_search {
        Some(if let Some(idx) = focus_match_idx {
            format!("({}/{match_count} matches)", idx + 1)
        } else {
            format!("({match_count} matches)")
        })
    } else {
        None
    };
    let title_path = display_file_path(file, false);
    let unresolved_comments = unresolved_comment_count_for_file(
        app.diff_comments(),
        &file.path,
        file.previous_path.as_deref(),
        app.hide_resolved_comments(),
    );
    let ci_annotations = ci_annotation_count_for_file(
        app.ci_annotation_map(),
        &file.path,
        file.previous_path.as_deref(),
    );
    let title_line = diff_file_title_line(
        DiffFileTitleMeta {
            path: &title_path,
            viewed: file.viewed,
            added: file.added,
            removed: file.removed,
            status: &file.status,
            unresolved_comments,
            ci_annotations,
            search_label: search_label.as_deref(),
        },
        area.width.saturating_sub(2) as usize,
    );
    let content_area = super::panel::ReviewPanel {
        title: None,
        footer: None,
        border_style,
        header: Some((title_line, Style::default().bg(bg_diff_file_header()))),
        subheader: app_diff_context_bar(app, area.width.saturating_sub(2) as usize)
            .map(|line| (line, Style::default())),
        search: diff_search_active.then(|| diff_search_line(app)),
    }
    .render(frame, area)
    .content;

    let ribbon_mode = app.side_ribbon_mode();
    let lockfile_raw_mode = app.lockfile_raw_mode();
    let smart_lockfile = file.lock_file_summary.is_some() && !lockfile_raw_mode;
    let comment_wrap_width = side_code_column_width(area.width, file.max_line(), ribbon_mode);
    let code_wrap_width = side_code_wrap_width(
        area.width,
        file.max_line(),
        app.diff_wrap_lines(),
        ribbon_mode,
    );
    let cached_layout = cached_side_layout(
        &annotated,
        &hunk_breadcrumbs,
        area.width,
        code_wrap_width,
        ribbon_mode,
        lockfile_raw_mode,
    );
    let pre_sbs_vis_h = content_area.height as usize;
    let (all_rows, diff_idx_map, overview_markers, hunk_header_rows, ribbons) =
        if let Some((rows, maps, diff_idx_map, overview_markers, hunk_header_rows, ribbons)) =
            cached_layout
        {
            app.restore_diff_cursor_maps(&maps);
            (
                rows,
                diff_idx_map,
                overview_markers,
                hunk_header_rows,
                ribbons,
            )
        } else {
            let diff_idx_map = Arc::new(build_diff_idx_map(&annotated));
            let (rows, _) = build_side_by_side_from_annotated_with_wrap(
                &annotated,
                threads_slice,
                pending_slice,
                0,
                usize::MAX,
                app,
                &hunk_breadcrumbs,
                comment_wrap_width,
                code_wrap_width,
            );
            let rows = Arc::new(rows);
            let (overview_markers, hunk_header_rows, ribbons) = store_side_layout(
                Arc::clone(&annotated),
                Arc::clone(&hunk_breadcrumbs),
                area.width,
                code_wrap_width,
                ribbon_mode,
                lockfile_raw_mode,
                Arc::clone(&rows),
                app.diff_cursor_maps(),
                Arc::clone(&diff_idx_map),
                app.moved_code(),
                file_index,
            );
            (
                rows,
                diff_idx_map,
                overview_markers,
                hunk_header_rows,
                ribbons,
            )
        };
    let total_lines = all_rows.len();
    app.set_cached_sbs_total_for_width(area.width, total_lines);
    let scroll = app
        .diff_scroll()
        .min(total_lines.saturating_sub(pre_sbs_vis_h));
    let any_right_overflow = render_side_rows(
        frame,
        SideRowsView {
            file,
            file_index,
            syntax,
            syntax_context: app,
            all_rows: &all_rows,
            hunk_header_rows: &hunk_header_rows,
            diff_idx_map: &diff_idx_map,
            file_highlights: &file_highlights,
            hidden_comment_lines: hidden_comment_lines.as_ref(),
            diff_query: &diff_query,
            has_search,
            focus_match_idx,
            focused,
            show_ws,
            scroll,
            cursor: app.diff_cursor(),
            h_scroll: app.diff_h_scroll(),
            code_wrap_width,
            line_length_indicator: app.line_length_indicator(),
            selection_anchor: app.comment_selection_anchor(),
            moved_code: app.moved_code(),
            ribbons: &ribbons,
            ribbon_mode,
            smart_lockfile,
        },
        content_area,
    );

    crate::ui::scrollbar::render_diff_overview_scrollbar(
        frame,
        area,
        total_lines,
        pre_sbs_vis_h,
        scroll,
        focused,
        &overview_markers,
    );
    if code_wrap_width.is_none() {
        crate::ui::scrollbar::render_horizontal_scroll_indicators(
            frame,
            area,
            app.diff_h_scroll(),
            any_right_overflow,
        );
    }
}
