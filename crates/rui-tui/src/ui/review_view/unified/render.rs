use super::*;

pub(super) struct UnifiedView<'a> {
    pub(super) files: &'a [DiffFile],
    pub(super) file_index: usize,
    pub(super) syntax: &'a SyntaxReference,
    pub(super) syntax_context: &'a dyn SyntaxContext,
    pub(super) comments_version: usize,
    pub(super) threads_slice: &'a [CommentThread],
    pub(super) pending_slice: &'a [PendingReviewComment],
    pub(super) hidden_comment_lines: Option<(HashSet<u64>, HashSet<u64>)>,
    pub(super) annotated: Arc<AnnotatedDiff>,
    pub(super) hunk_breadcrumbs: Arc<Vec<Option<String>>>,
    pub(super) file_highlights: Arc<super::syntax::FileHighlights>,
    pub(super) diff_query: String,
    pub(super) focus_match_idx: Option<usize>,
    pub(super) diff_search_active: bool,
    pub(super) subheader: Option<Line<'static>>,
    pub(super) search_line: Line<'static>,
    pub(super) focused: bool,
    pub(super) diff_scroll: usize,
    pub(super) diff_h_scroll: usize,
    pub(super) diff_cursor: usize,
    pub(super) comment_selection_anchor: Option<usize>,
    pub(super) expanded_ranges: &'a HashMap<(usize, ContextExpandTarget), Vec<String>>,
    pub(super) adaptive_fold_expanded: &'a HashSet<(usize, usize)>,
    pub(super) indent_fold_expanded: &'a HashSet<(usize, usize)>,
    pub(super) density_mode: DensityMode,
    pub(super) density_fold_expanded: &'a HashSet<(usize, usize)>,
    pub(super) moved_code: &'a MovedCodeMap,
    pub(super) diff_ignore_whitespace: bool,
    pub(super) show_whitespace: bool,
    pub(super) line_length_indicator: Option<usize>,
    pub(super) diff_comments: &'a HashMap<String, Vec<CommentThread>>,
    pub(super) hide_resolved_comments: bool,
    pub(super) ci_annotation_map: &'a CiAnnotationMap,
    pub(super) lock_summary_lines: usize,
    pub(super) lockfile_raw_mode: bool,
    pub(super) dual_ln: bool,
    pub(super) ln_w: usize,
    pub(super) ln_col_width: u16,
    pub(super) gutter_width: u16,
    pub(super) comment_wrap_width: usize,
    pub(super) code_wrap_width: Option<usize>,
}

pub(super) fn render_unified(
    frame: &mut Frame,
    view: UnifiedView<'_>,
    area: ratatui::layout::Rect,
) -> (DiffCursorMaps, usize) {
    let layout = get_or_build_unified_layout(&view);
    let total_items = layout.rows.len();

    let UnifiedView {
        files,
        file_index,
        syntax,
        syntax_context,
        comments_version,
        threads_slice,
        pending_slice,
        hidden_comment_lines,
        annotated,
        hunk_breadcrumbs,
        file_highlights,
        diff_query,
        focus_match_idx,
        diff_search_active,
        subheader,
        search_line,
        focused,
        diff_scroll,
        diff_h_scroll,
        diff_cursor,
        comment_selection_anchor,
        expanded_ranges,
        adaptive_fold_expanded: _,
        indent_fold_expanded: _,
        density_mode,
        density_fold_expanded: _,
        moved_code,
        diff_ignore_whitespace,
        show_whitespace,
        line_length_indicator,
        diff_comments,
        hide_resolved_comments,
        ci_annotation_map,
        lock_summary_lines: _,
        lockfile_raw_mode,
        dual_ln,
        ln_w,
        ln_col_width,
        gutter_width,
        comment_wrap_width,
        code_wrap_width,
    } = view;
    let file = &files[file_index];
    let border_style = review_border(focused);
    let syntax_ctx = Some((syntax_context.syntax_set(), syntax_context.theme()));
    let has_search = !diff_query.is_empty();
    let rows = layout.rows.as_slice();
    let hunk_review_hints = layout.hunk_review_hints.as_slice();
    let hunk_header_rows = layout.hunk_header_rows.as_slice();

    // borders (2) + dedicated file-header strip (1) + optional context strip + optional search row
    let pre_inner_h = area
        .height
        .saturating_sub(3 + u16::from(subheader.is_some())) as usize;
    let pre_vis_h = if diff_search_active {
        pre_inner_h.saturating_sub(1)
    } else {
        pre_inner_h
    };
    let pre_max_scroll = total_items.saturating_sub(pre_vis_h);
    let pre_scroll = diff_scroll.min(pre_max_scroll);
    let vis_end = (pre_scroll + pre_vis_h).min(total_items);

    let (total_match_count, mut running_match_idx) = if has_search {
        let mut total = 0usize;
        let mut before_scroll = 0usize;
        for (row_idx, row) in rows.iter().enumerate() {
            if let UnifiedRow::DiffLine {
                line_idx,
                wrap_offset: 0,
            } = row
                && contains_case_insensitive_lower(&annotated.lines[*line_idx].content, &diff_query)
            {
                total += 1;
                if row_idx < pre_scroll {
                    before_scroll += 1;
                }
            }
        }
        (total, before_scroll)
    } else {
        (0, 0)
    };

    // O(log H) sticky hunk header lookup
    let first_header_at_or_after = hunk_header_rows
        .partition_point(|&(row_idx, _, _)| should_update_sticky_header(row_idx, pre_scroll));
    let top_row_is_hunk_header = hunk_header_rows
        .get(first_header_at_or_after)
        .is_some_and(|&(row_idx, _, _)| row_idx == pre_scroll);
    let cursor_on_top_row = focused && diff_cursor == pre_scroll;
    let show_sticky_header = !top_row_is_hunk_header && !cursor_on_top_row;
    let (sticky_header, sticky_breadcrumb) = if first_header_at_or_after > 0 {
        let (_, line_idx, hunk_idx) = hunk_header_rows[first_header_at_or_after - 1];
        (
            Some(annotated.lines[line_idx].content.as_str()),
            hunk_breadcrumbs.get(hunk_idx).and_then(|b| b.as_deref()),
        )
    } else {
        (None, None)
    };

    let ln_style = Style::default().fg(fg_line_number());
    let ln_empty: String = " ".repeat(ln_col_width as usize);
    let ln_empty_item = ListItem::new(Span::styled(ln_empty.clone(), ln_style));
    let ln_empty_cursor_item = ListItem::new(Span::styled(
        ln_empty,
        Style::default().fg(fg_ln_cursor()).bg(cursor_bg()),
    ));
    let expanded_bg = crate::ui::theme::expanded_context_bg();
    let expanded_ln_style = Style::default()
        .fg(crate::ui::theme::expanded_context_ln())
        .bg(expanded_bg);

    #[derive(Clone, Copy)]
    struct GutterCell {
        fg: Color,
        bg: Color,
        bar: &'static str,
        sign: &'static str,
        sign_bg: Option<Color>,
    }

    let vis_len = vis_end.saturating_sub(pre_scroll);
    let mut items: Vec<ListItem> = Vec::with_capacity(vis_len);
    let mut ln_items: Vec<ListItem> = Vec::with_capacity(vis_len);
    let mut gutter_colors: Vec<Option<GutterCell>> = Vec::with_capacity(vis_len);
    let mut fold_anchor_cursor_map: HashMap<usize, (usize, usize)> = HashMap::new();

    let h_scroll = diff_h_scroll;
    let code_col_width = area
        .width
        .saturating_sub(2 + gutter_width + 1 + ln_col_width) as usize;
    let mut any_right_overflow = false;
    let cursor = diff_cursor;
    let sel_range = if focused {
        comment_selection_anchor.map(|a| (a.min(cursor), a.max(cursor)))
    } else {
        None
    };
    let mut cursor_handled = false;

    // Cache materialized multi-line comment / pending / wrapped diff items across adjacent visible rows
    let mut cached_comment_items: Option<(usize, Vec<ListItem<'static>>)> = None;
    let mut cached_pending_items: Option<(usize, Vec<ListItem<'static>>)> = None;
    let mut cached_wrapped_diff_line: Option<(usize, Vec<Line<'static>>, bool, bool)> = None;

    for (vis_offset, row) in rows[pre_scroll..vis_end].iter().enumerate() {
        let current_idx = pre_scroll + vis_offset;
        let is_cursor = focused && current_idx == cursor;
        let is_selected = sel_range.is_some_and(|(s, e)| current_idx >= s && current_idx <= e);

        match row {
            UnifiedRow::LockSummaryHeader => {
                if let Some(ref summary) = file.lock_file_summary {
                    if is_cursor {
                        cursor_handled = true;
                    }
                    ln_items.push(if is_cursor {
                        ln_empty_cursor_item.clone()
                    } else {
                        ln_empty_item.clone()
                    });
                    let mode_hint = if lockfile_raw_mode {
                        " · vx smart"
                    } else {
                        " · vx raw"
                    };
                    let header = Line::from(vec![
                        Span::styled(
                            " Lock file summary ",
                            Style::default()
                                .fg(crate::ui::theme::cyan())
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!(
                                "({} updated, {} added, {} removed){mode_hint}",
                                summary.updates.len(),
                                summary.added.len(),
                                summary.removed.len(),
                            ),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ),
                    ]);
                    let mut item = ListItem::new(header);
                    if is_cursor {
                        item = item.style(Style::default().bg(cursor_bg()));
                    }
                    items.push(item);
                }
            }
            UnifiedRow::LockSummaryUpdate(idx) => {
                if let Some(ref summary) = file.lock_file_summary
                    && let Some(upd) = summary.updates.get(*idx)
                {
                    if is_cursor {
                        cursor_handled = true;
                    }
                    ln_items.push(if is_cursor {
                        ln_empty_cursor_item.clone()
                    } else {
                        ln_empty_item.clone()
                    });
                    let (label_color, arrow_color) = match upd.change_type {
                        crate::pipeline::lockfile::VersionChange::Major => {
                            (crate::ui::theme::red(), crate::ui::theme::red())
                        }
                        crate::pipeline::lockfile::VersionChange::Minor => {
                            (crate::ui::theme::yellow(), crate::ui::theme::yellow())
                        }
                        _ => (crate::ui::theme::dark_gray(), crate::ui::theme::dark_gray()),
                    };
                    let label = upd.change_type.label();
                    let mut spans = vec![
                        Span::styled("   ", Style::default()),
                        Span::styled(&upd.name, Style::default().fg(crate::ui::theme::white())),
                        Span::styled(
                            format!(" {} ", upd.from),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ),
                        Span::styled("\u{2192} ", Style::default().fg(arrow_color)),
                        Span::styled(
                            upd.to.clone(),
                            Style::default().fg(crate::ui::theme::white()),
                        ),
                    ];
                    if !label.is_empty() {
                        spans.push(Span::styled(
                            format!(" ({label})"),
                            Style::default().fg(label_color),
                        ));
                    }
                    let mut item = ListItem::new(Line::from(spans));
                    if is_cursor {
                        item = item.style(Style::default().bg(cursor_bg()));
                    }
                    items.push(item);
                }
            }
            UnifiedRow::LockSummaryAdded(idx) => {
                if let Some(ref summary) = file.lock_file_summary
                    && let Some(pkg) = summary.added.get(*idx)
                {
                    if is_cursor {
                        cursor_handled = true;
                    }
                    ln_items.push(if is_cursor {
                        ln_empty_cursor_item.clone()
                    } else {
                        ln_empty_item.clone()
                    });
                    let line = Line::from(vec![
                        Span::styled("   + ", Style::default().fg(crate::ui::theme::green())),
                        Span::styled(&pkg.name, Style::default().fg(crate::ui::theme::green())),
                        Span::styled(
                            format!(" {}", pkg.version),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ),
                    ]);
                    let mut item = ListItem::new(line);
                    if is_cursor {
                        item = item.style(Style::default().bg(cursor_bg()));
                    }
                    items.push(item);
                }
            }
            UnifiedRow::LockSummaryRemoved(idx) => {
                if let Some(ref summary) = file.lock_file_summary
                    && let Some(pkg) = summary.removed.get(*idx)
                {
                    if is_cursor {
                        cursor_handled = true;
                    }
                    ln_items.push(if is_cursor {
                        ln_empty_cursor_item.clone()
                    } else {
                        ln_empty_item.clone()
                    });
                    let line = Line::from(vec![
                        Span::styled("   - ", Style::default().fg(crate::ui::theme::red())),
                        Span::styled(&pkg.name, Style::default().fg(crate::ui::theme::red())),
                        Span::styled(
                            format!(" {}", pkg.version),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ),
                    ]);
                    let mut item = ListItem::new(line);
                    if is_cursor {
                        item = item.style(Style::default().bg(cursor_bg()));
                    }
                    items.push(item);
                }
            }
            UnifiedRow::LockSummaryBlank => {
                if is_cursor {
                    cursor_handled = true;
                }
                ln_items.push(if is_cursor {
                    ln_empty_cursor_item.clone()
                } else {
                    ln_empty_item.clone()
                });
                let mut item = ListItem::new(Line::from(Span::raw("")));
                if is_cursor {
                    item = item.style(Style::default().bg(cursor_bg()));
                }
                items.push(item);
            }
            UnifiedRow::FileComment { thread_idx, offset } => {
                if cached_comment_items
                    .as_ref()
                    .is_none_or(|(ti, _)| *ti != *thread_idx)
                {
                    let rendered = comment_items(
                        &threads_slice[*thread_idx],
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    cached_comment_items = Some((*thread_idx, rendered));
                }
                let ci = cached_comment_items
                    .as_ref()
                    .and_then(|(_, list)| list.get(*offset))
                    .cloned()
                    .unwrap_or_else(|| ListItem::new(Line::default()));
                if is_cursor {
                    cursor_handled = true;
                }
                ln_items.push(if is_cursor {
                    ln_empty_cursor_item.clone()
                } else {
                    ln_empty_item.clone()
                });
                items.push(if is_cursor {
                    ci.style(Style::default().bg(cursor_bg()))
                } else {
                    ci
                });
            }
            UnifiedRow::FilePending {
                pending_idx,
                offset,
            } => {
                if cached_pending_items
                    .as_ref()
                    .is_none_or(|(pi, _)| *pi != *pending_idx)
                {
                    let rendered = pending_comment_items(
                        &pending_slice[*pending_idx],
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    cached_pending_items = Some((*pending_idx, rendered));
                }
                let pi_item = cached_pending_items
                    .as_ref()
                    .and_then(|(_, list)| list.get(*offset))
                    .cloned()
                    .unwrap_or_else(|| ListItem::new(Line::default()));
                if is_cursor {
                    cursor_handled = true;
                }
                ln_items.push(if is_cursor {
                    ln_empty_cursor_item.clone()
                } else {
                    ln_empty_item.clone()
                });
                items.push(if is_cursor {
                    pi_item.style(Style::default().bg(cursor_bg()))
                } else {
                    pi_item
                });
            }
            UnifiedRow::AdaptiveFold {
                line_idx,
                hidden_count,
            } => {
                fold_anchor_cursor_map.insert(
                    current_idx,
                    (annotated.lines[*line_idx].diff_idx, vis_offset),
                );
                let text = format!(" ⋯ {} lines ⋯", hidden_count);
                let (style, row_bg, ln_s) = if is_selected {
                    (
                        Style::default()
                            .fg(super::syntax::fg_fold())
                            .bg(bg_range_selection()),
                        bg_range_selection(),
                        Style::default().fg(fg_ln_cursor()).bg(bg_range_selection()),
                    )
                } else if is_cursor {
                    (
                        fold_placeholder_style(true),
                        cursor_bg(),
                        Style::default().fg(fg_ln_cursor()).bg(cursor_bg()),
                    )
                } else {
                    let s = fold_placeholder_style(false);
                    (s, bg_fold(), s)
                };
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(
                    ListItem::new(Line::from(Span::styled(text, style)))
                        .style(Style::default().bg(row_bg)),
                );
                ln_items.push(
                    ListItem::new(Span::styled(fold_placeholder_gutter(ln_col_width), ln_s))
                        .style(Style::default().bg(row_bg)),
                );
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(Some(GutterCell {
                    fg: bg_fold(),
                    bg: bg_fold(),
                    bar: " ",
                    sign: " ",
                    sign_bg: Some(bg_fold()),
                }));
            }
            UnifiedRow::DensityFold {
                line_idx,
                hidden_count,
            } => {
                let line_idx = *line_idx;
                let hidden_count = *hidden_count;
                let is_signal = density_mode == DensityMode::Signal;
                let (text, mut style, ln_text, ln_s) = if is_signal {
                    let (peek_offset, peek) =
                        density_signal_peek_for_run(&annotated.lines, line_idx, hidden_count);
                    let peek_line = &annotated.lines[line_idx + peek_offset];
                    fold_anchor_cursor_map.insert(current_idx, (peek_line.diff_idx, vis_offset));
                    (
                        format!(
                            "{} · {peek}",
                            density_change_summary(
                                &annotated.lines[line_idx..line_idx + hidden_count]
                            )
                        ),
                        fold_peek_style(is_cursor),
                        fold_peek_gutter(ln_col_width, peek_line.old_line.or(peek_line.new_line)),
                        fold_peek_gutter_style(is_cursor),
                    )
                } else {
                    (
                        density_placeholder_label(density_mode, hidden_count),
                        fold_placeholder_style(is_cursor),
                        fold_placeholder_gutter(ln_col_width),
                        fold_placeholder_style(is_cursor),
                    )
                };
                let row_bg = if is_selected {
                    style = style.bg(bg_range_selection());
                    Some(bg_range_selection())
                } else if is_cursor {
                    Some(cursor_bg())
                } else if !is_signal {
                    Some(bg_fold())
                } else {
                    None
                };
                let mut item = ListItem::new(Line::from(Span::styled(text, style)));
                if let Some(bg) = row_bg {
                    item = item.style(Style::default().bg(bg));
                }
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(item);
                let effective_ln_s = if is_selected {
                    Style::default().fg(fg_ln_cursor()).bg(bg_range_selection())
                } else if is_cursor {
                    Style::default().fg(fg_ln_cursor()).bg(cursor_bg())
                } else {
                    ln_s
                };
                let mut ln_item = ListItem::new(Span::styled(ln_text, effective_ln_s));
                if let Some(bg) = row_bg {
                    ln_item = ln_item.style(Style::default().bg(bg));
                }
                ln_items.push(ln_item);
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                if is_signal {
                    let (fg, bg, ch) = fold_peek_bar_colors();
                    gutter_colors.push(Some(GutterCell {
                        fg,
                        bg,
                        bar: ch,
                        sign: " ",
                        sign_bg: None,
                    }));
                } else {
                    gutter_colors.push(Some(GutterCell {
                        fg: bg_fold(),
                        bg: bg_fold(),
                        bar: " ",
                        sign: " ",
                        sign_bg: Some(bg_fold()),
                    }));
                }
            }
            UnifiedRow::Substitution { summary } => {
                let sub_text = format!(" {} {summary}", crate::ui::icons::substitution_symbol());
                let sub_style = Style::default().fg(crate::ui::theme::substitution_fg());
                items.push(ListItem::new(Line::from(Span::styled(sub_text, sub_style))));
                ln_items.push(ListItem::new(Span::styled(
                    " ".repeat(ln_col_width as usize),
                    Style::default(),
                )));
            }
            UnifiedRow::HunkSep => {
                let sep_bg = crate::ui::theme::surface_subtle();
                items.push(ListItem::new(Line::from("")).style(Style::default().bg(sep_bg)));
                ln_items.push(ListItem::new(Span::styled(
                    " ".repeat(ln_col_width as usize),
                    Style::default().bg(sep_bg),
                )));
            }
            UnifiedRow::ClusterHeader { summary } => {
                let style = Style::default()
                    .fg(crate::ui::theme::cluster_header_fg())
                    .add_modifier(Modifier::BOLD);
                let mut item = ListItem::new(Line::from(Span::styled(summary.clone(), style)));
                if is_cursor {
                    item = item.style(Style::default().bg(cursor_bg()));
                    cursor_handled = true;
                }
                items.push(item);
                ln_items.push(if is_cursor {
                    ln_empty_cursor_item.clone()
                } else {
                    ln_empty_item.clone()
                });
            }
            UnifiedRow::ExpandedContext {
                target,
                line_offset,
                old_line,
                new_line,
                wrap_offset,
            } => {
                let line_text = expanded_ranges
                    .get(&(file_index, *target))
                    .and_then(|lines| lines.get(*line_offset))
                    .map(String::as_str)
                    .unwrap_or("");
                let line_text = crate::types::replace_tabs(line_text);
                let ln_text = if *wrap_offset > 0 {
                    let w = (ln_col_width as usize).saturating_sub(1);
                    if w > 0 {
                        format!("{:>w$} ", "↪")
                    } else {
                        "↪".to_string()
                    }
                } else if dual_ln {
                    format!("{:>w$} {:>w$}", old_line, new_line, w = ln_w)
                } else {
                    format!("{:>w$} ", new_line, w = ln_w)
                };
                let ln_s = if is_selected {
                    Style::default().fg(fg_ln_cursor()).bg(bg_range_selection())
                } else if is_cursor {
                    Style::default().fg(fg_ln_cursor()).bg(cursor_bg())
                } else {
                    expanded_ln_style
                };
                ln_items.push(ListItem::new(Span::styled(ln_text, ln_s)));
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(Some(GutterCell {
                    fg: expanded_bg,
                    bg: expanded_bg,
                    bar: " ",
                    sign: " ",
                    sign_bg: Some(expanded_bg),
                }));
                let highlighted_spans =
                    cached_highlight(&line_text, syntax, syntax_context, Some(expanded_bg), true);
                let mut exp_spans = Vec::with_capacity(highlighted_spans.len() + 1);
                exp_spans.push(Span::styled(" ", Style::default().bg(expanded_bg)));
                exp_spans.extend(highlighted_spans);
                let exp_line = Line::from(exp_spans);
                let content = match code_wrap_width {
                    Some(width) => wrap_styled_code_line(exp_line, width)
                        .get(*wrap_offset)
                        .cloned()
                        .unwrap_or_default(),
                    None => {
                        let (clipped, overflow) =
                            clip_line_horizontal(exp_line, h_scroll, code_col_width);
                        any_right_overflow |= overflow;
                        clipped
                    }
                };
                let content = if is_selected {
                    selection_highlight_line(content, bg_range_selection())
                } else if is_cursor {
                    cursor_highlight_line(content)
                } else {
                    content
                };
                let mut exp_item = ListItem::new(content);
                if is_selected {
                    exp_item = exp_item.style(Style::default().bg(bg_range_selection()));
                    cursor_handled = true;
                } else if is_cursor {
                    exp_item = exp_item.style(Style::default().bg(cursor_bg()));
                    cursor_handled = true;
                } else {
                    exp_item = exp_item.style(Style::default().bg(expanded_bg));
                }
                items.push(exp_item);
            }
            UnifiedRow::HunkHeader { line_idx, hunk_idx } => {
                let aline = &annotated.lines[*line_idx];
                fold_anchor_cursor_map.insert(current_idx, (aline.diff_idx, vis_offset));
                let content_w = area
                    .width
                    .saturating_sub(2 + gutter_width + 1 + ln_col_width);
                let bc = hunk_breadcrumbs.get(*hunk_idx).and_then(|b| b.as_deref());
                let header_badge = hunk_review_hints.get(*hunk_idx).copied().flatten();
                let effective_hunks = preprocess_hunks(&file.hunks, diff_ignore_whitespace);
                let hidden_gap = remaining_hidden_gap(
                    effective_hunks.as_ref(),
                    expanded_ranges,
                    file_index,
                    *hunk_idx,
                );
                let header_line = hunk_header_line_with_badge_and_gap(
                    &aline.content,
                    content_w,
                    bc,
                    header_badge,
                    hidden_gap,
                );
                let header_line = if is_selected {
                    selection_highlight_line(header_line, bg_range_selection())
                } else if is_cursor {
                    cursor_highlight_line(header_line)
                } else {
                    header_line
                };
                let mut header_item = ListItem::new(header_line);
                if is_selected {
                    header_item = header_item.style(Style::default().bg(bg_range_selection()));
                } else if is_cursor {
                    header_item = header_item.style(Style::default().bg(cursor_bg()));
                } else {
                    header_item = header_item.style(Style::default().bg(bg_hunk_header()));
                }
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(header_item);
                let ln_sep_style = Style::default().fg(fg_hunk_sep()).bg(bg_hunk_header());
                let ln_header_style = if is_selected {
                    Style::default().fg(fg_ln_cursor()).bg(bg_range_selection())
                } else if is_cursor {
                    Style::default().fg(fg_ln_cursor()).bg(cursor_bg())
                } else {
                    ln_sep_style
                };
                let ln_sep: String = "─".repeat(ln_col_width as usize);
                ln_items.push(ListItem::new(Span::styled(ln_sep, ln_header_style)));
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(Some(GutterCell {
                    fg: fg_hunk_sep(),
                    bg: bg_hunk_header(),
                    bar: "─",
                    sign: "─",
                    sign_bg: Some(bg_hunk_header()),
                }));
            }
            UnifiedRow::IndentFold { block_count } => {
                let fold_text = format!(" ⋯ {} re-indented lines ⋯", block_count / 2);
                let (fold_style, row_bg, ln_s) = if is_selected {
                    (
                        Style::default()
                            .fg(super::syntax::fg_fold())
                            .bg(bg_range_selection()),
                        bg_range_selection(),
                        Style::default().fg(fg_ln_cursor()).bg(bg_range_selection()),
                    )
                } else if is_cursor {
                    (
                        fold_placeholder_style(true),
                        cursor_bg(),
                        Style::default().fg(fg_ln_cursor()).bg(cursor_bg()),
                    )
                } else {
                    let s = fold_placeholder_style(false);
                    (s, bg_fold(), s)
                };
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(
                    ListItem::new(Line::from(Span::styled(fold_text, fold_style)))
                        .style(Style::default().bg(row_bg)),
                );
                ln_items.push(
                    ListItem::new(Span::styled(fold_placeholder_gutter(ln_col_width), ln_s))
                        .style(Style::default().bg(row_bg)),
                );
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(Some(GutterCell {
                    fg: bg_fold(),
                    bg: bg_fold(),
                    bar: " ",
                    sign: " ",
                    sign_bg: Some(bg_fold()),
                }));
            }
            UnifiedRow::MovedHeader { line_idx } => {
                let aline = &annotated.lines[*line_idx];
                if let Some(block) = moved_code.block(file_index, aline.diff_idx) {
                    let partner_path = &files[block.partner_file_index].path;
                    let label = moved_block_label(aline.kind, &file.path, partner_path, block);
                    items.push(ListItem::new(Line::from(Span::styled(
                        format!(" {label}"),
                        Style::default().fg(crate::ui::theme::dark_gray()),
                    ))));
                } else {
                    items.push(ListItem::new(Line::default()));
                }
                ln_items.push(ListItem::new(Span::styled(
                    " ".repeat(ln_col_width as usize),
                    Style::default().fg(crate::ui::theme::dark_gray()),
                )));
            }
            UnifiedRow::DiffLine {
                line_idx,
                wrap_offset,
            } => {
                let line_idx = *line_idx;
                let wrap_offset = *wrap_offset;
                let aline = &annotated.lines[line_idx];
                let format_ln = |old: Option<u64>, new: Option<u64>| -> String {
                    if dual_ln {
                        match (old, new) {
                            (Some(o), Some(n)) => format!("{:>w$} {:>w$}", o, n, w = ln_w),
                            (Some(o), None) => format!("{:>w$} {:>w$}", o, "", w = ln_w),
                            (None, Some(n)) => format!("{:>w$} {:>w$}", "", n, w = ln_w),
                            (None, None) => format!("{:>w$} {:>w$}", "", "", w = ln_w),
                        }
                    } else {
                        let ln = if aline.kind == AnnotatedLineKind::Removed {
                            old.or(new)
                        } else {
                            new.or(old)
                        };
                        match ln {
                            Some(n) => format!("{:>w$} ", n, w = ln_w),
                            None => " ".repeat(ln_w + 1),
                        }
                    }
                };
                let ln_text = if wrap_offset > 0 {
                    let w = (ln_col_width as usize).saturating_sub(1);
                    if w > 0 {
                        format!("{:>w$} ", "↪")
                    } else {
                        "↪".to_string()
                    }
                } else if aline.is_moved {
                    if let Some(partner) = moved_code.partner(file_index, aline.diff_idx) {
                        let ln_total = ln_col_width as usize;
                        if let Some(marker) = moved_line_no_marker(file_index, aline.kind, partner)
                        {
                            format!("{marker:>w$} ", w = ln_total.saturating_sub(1))
                        } else {
                            format_ln(aline.old_line, aline.new_line)
                        }
                    } else {
                        format_ln(aline.old_line, aline.new_line)
                    }
                } else {
                    format_ln(aline.old_line, aline.new_line)
                };
                let ln_bg = match (aline.kind, aline.is_moved) {
                    (AnnotatedLineKind::Added, true) => Some(bg_moved_added()),
                    (AnnotatedLineKind::Added, false) => Some(bg_added()),
                    (AnnotatedLineKind::Removed, true) => Some(bg_moved_removed()),
                    (AnnotatedLineKind::Removed, false) => Some(bg_removed()),
                    _ => None,
                };
                let gutter_bg = match (aline.kind, aline.is_moved) {
                    (AnnotatedLineKind::Added, true) => Some(bg_gutter_moved_added()),
                    (AnnotatedLineKind::Added, false) => Some(bg_gutter_added()),
                    (AnnotatedLineKind::Removed, true) => Some(bg_gutter_moved_removed()),
                    (AnnotatedLineKind::Removed, false) => Some(bg_gutter_removed()),
                    _ => None,
                };
                let has_hidden_comment =
                    hidden_comment_lines
                        .as_ref()
                        .is_some_and(|(old_set, new_set)| match aline.kind {
                            AnnotatedLineKind::Added => {
                                aline.new_line.is_some_and(|l| new_set.contains(&l))
                            }
                            AnnotatedLineKind::Removed => {
                                aline.old_line.is_some_and(|l| old_set.contains(&l))
                            }
                            _ => {
                                aline.old_line.is_some_and(|l| old_set.contains(&l))
                                    || aline.new_line.is_some_and(|l| new_set.contains(&l))
                            }
                        });
                let sel_bg = bg_range_selection();
                let ln_item_style = if is_selected {
                    Style::default().fg(fg_ln_cursor()).bg(sel_bg)
                } else if is_cursor {
                    let bg = gutter_bg.map(brighten_color).unwrap_or(cursor_bg());
                    Style::default().fg(fg_ln_cursor()).bg(bg)
                } else if let Some(bg) = gutter_bg {
                    Style::default().fg(crate::ui::theme::white()).bg(bg)
                } else if has_hidden_comment {
                    Style::default()
                        .fg(fg_hidden_comment())
                        .bg(bg_hidden_comment())
                } else {
                    ln_style
                };
                let mut ln_item = ListItem::new(Span::styled(ln_text, ln_item_style));
                if !is_selected && !is_cursor {
                    if has_hidden_comment && gutter_bg.is_none() {
                        ln_item = ln_item.style(Style::default().bg(bg_hidden_comment()));
                    } else if let Some(bg) = gutter_bg {
                        ln_item = ln_item.style(Style::default().bg(bg));
                    }
                }
                ln_items.push(ln_item);
                let imp = aline.importance;
                let is_critical = imp == crate::pipeline::types::LineImportance::Critical;
                let gutter_ch =
                    moved_gutter_char(&annotated.lines, line_idx, moved_code, file_index);
                let sign_ch = if wrap_offset > 0 {
                    " "
                } else {
                    match aline.kind {
                        AnnotatedLineKind::Added => "+",
                        AnnotatedLineKind::Removed => "-",
                        _ => " ",
                    }
                };
                let gutter_color = match (aline.kind, aline.is_moved, is_critical) {
                    (AnnotatedLineKind::Added, true, _) => Some(GutterCell {
                        fg: crate::ui::theme::blue(),
                        bg: bg_gutter_moved_added(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_moved_added()),
                    }),
                    (AnnotatedLineKind::Added, false, true) => Some(GutterCell {
                        fg: fg_gutter_added_critical(),
                        bg: bg_gutter_added_critical(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_added_critical()),
                    }),
                    (AnnotatedLineKind::Added, false, false) => Some(GutterCell {
                        fg: fg_gutter_added(),
                        bg: bg_gutter_added(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_added()),
                    }),
                    (AnnotatedLineKind::Removed, true, _) => Some(GutterCell {
                        fg: crate::ui::theme::magenta(),
                        bg: bg_gutter_moved_removed(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_moved_removed()),
                    }),
                    (AnnotatedLineKind::Removed, false, true) => Some(GutterCell {
                        fg: fg_gutter_removed_critical(),
                        bg: bg_gutter_removed_critical(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_removed_critical()),
                    }),
                    (AnnotatedLineKind::Removed, false, false) => Some(GutterCell {
                        fg: fg_gutter_removed(),
                        bg: bg_gutter_removed(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_removed()),
                    }),
                    _ => None,
                };
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(gutter_color);

                if cached_wrapped_diff_line
                    .as_ref()
                    .is_none_or(|(cached_idx, _, _, _)| *cached_idx != line_idx)
                {
                    let precomputed = file_highlights.get(line_idx).map(|v| v.as_slice());
                    let show_ws = show_whitespace;
                    let dl = if show_ws && precomputed.is_none() {
                        let vis = visualize_whitespace(&aline.content);
                        match aline.kind {
                            AnnotatedLineKind::Context => DiffLine::Context(vis),
                            AnnotatedLineKind::Added => DiffLine::Added(vis),
                            AnnotatedLineKind::Removed => DiffLine::Removed(vis),
                            _ => aline.to_diff_line(),
                        }
                    } else {
                        aline.to_diff_line()
                    };
                    let diff_line = diff_line_to_line(
                        &dl,
                        aline.paired_content.as_deref(),
                        syntax,
                        syntax_context,
                        aline.is_moved,
                        aline.importance < crate::pipeline::types::LineImportance::Medium,
                        aline.is_reformat_significant,
                        precomputed,
                        show_ws,
                    );
                    let diff_line = if code_wrap_width.is_none()
                        && let Some(limit) = line_length_indicator
                    {
                        append_line_length_marker(diff_line, &aline.content, limit)
                    } else {
                        diff_line
                    };
                    let (diff_line, is_match, is_focused_match) = if has_search {
                        if contains_case_insensitive_lower(&aline.content, &diff_query) {
                            let match_idx = if wrap_offset == 0 {
                                let idx = running_match_idx;
                                running_match_idx += 1;
                                idx
                            } else {
                                running_match_idx.saturating_sub(1)
                            };
                            let focused_match = focus_match_idx == Some(match_idx);
                            (
                                highlight_search_in_line(diff_line, &diff_query, focused_match),
                                true,
                                focused_match,
                            )
                        } else {
                            (diff_line, false, false)
                        }
                    } else {
                        (diff_line, false, false)
                    };
                    let wrapped = match code_wrap_width {
                        Some(width) => wrap_styled_code_line(diff_line, width),
                        None => {
                            let (clipped, overflow) =
                                clip_line_horizontal(diff_line, h_scroll, code_col_width);
                            any_right_overflow |= overflow;
                            vec![clipped]
                        }
                    };
                    cached_wrapped_diff_line =
                        Some((line_idx, wrapped, is_match, is_focused_match));
                }
                let (_, ref wrapped_lines, is_match, is_focused_match) =
                    *cached_wrapped_diff_line.as_ref().unwrap();
                let diff_line = wrapped_lines.get(wrap_offset).cloned().unwrap_or_default();
                let diff_line = if is_selected {
                    selection_highlight_line(diff_line, sel_bg)
                } else if is_cursor {
                    cursor_highlight_line(diff_line)
                } else {
                    diff_line
                };
                let mut item = ListItem::new(diff_line);
                if is_selected {
                    item = item.style(Style::default().bg(sel_bg));
                } else if is_match {
                    let bg = if is_focused_match {
                        crate::ui::theme::search_match_focused_bg()
                    } else {
                        crate::ui::theme::search_match_bg()
                    };
                    let bg = if is_cursor { brighten_color(bg) } else { bg };
                    item = item.style(Style::default().bg(bg));
                } else if is_cursor {
                    let bg = match ln_bg {
                        Some(color) => brighten_color(color),
                        None => cursor_bg(),
                    };
                    item = item.style(Style::default().bg(bg));
                } else if let Some(bg) = ln_bg {
                    item = item.style(Style::default().bg(bg));
                }
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(item);
            }
            UnifiedRow::CiAnnotation { line_idx, ann_idx } => {
                let ann = &annotated.lines[*line_idx].ci_annotations[*ann_idx];
                ln_items.push(ln_empty_item.clone());
                items.push(ci_annotation_item(ann));
            }
            UnifiedRow::LineComment { thread_idx, offset } => {
                if cached_comment_items
                    .as_ref()
                    .is_none_or(|(ti, _)| *ti != *thread_idx)
                {
                    let rendered = comment_items(
                        &threads_slice[*thread_idx],
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    cached_comment_items = Some((*thread_idx, rendered));
                }
                let ci = cached_comment_items
                    .as_ref()
                    .and_then(|(_, list)| list.get(*offset))
                    .cloned()
                    .unwrap_or_else(|| ListItem::new(Line::default()));
                ln_items.push(ln_empty_item.clone());
                items.push(ci);
            }
            UnifiedRow::LinePending {
                pending_idx,
                offset,
            } => {
                if cached_pending_items
                    .as_ref()
                    .is_none_or(|(pi, _)| *pi != *pending_idx)
                {
                    let rendered = pending_comment_items(
                        &pending_slice[*pending_idx],
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    cached_pending_items = Some((*pending_idx, rendered));
                }
                let pi_item = cached_pending_items
                    .as_ref()
                    .and_then(|(_, list)| list.get(*offset))
                    .cloned()
                    .unwrap_or_else(|| ListItem::new(Line::default()));
                ln_items.push(ln_empty_item.clone());
                items.push(pi_item);
            }
            UnifiedRow::Truncated => {
                ln_items.push(ListItem::new(Span::raw("")));
                items.push(ListItem::new(Line::from(vec![
                    Span::styled(
                        format!(
                            "  {} Diff truncated by GitHub — press ",
                            crate::ui::icons::warning_symbol()
                        ),
                        Style::default().fg(crate::ui::theme::yellow()),
                    ),
                    Span::styled(
                        "Ctrl-l",
                        Style::default()
                            .fg(crate::ui::theme::yellow())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        " to load full diff",
                        Style::default().fg(crate::ui::theme::yellow()),
                    ),
                ])));
            }
        }
    }

    if let Some(UnifiedRow::HunkHeader { line_idx, .. }) = rows.get(cursor) {
        fold_anchor_cursor_map.entry(cursor).or_insert((
            annotated.lines[*line_idx].diff_idx,
            cursor.saturating_sub(pre_scroll),
        ));
    }

    let search_label = if has_search {
        Some(if let Some(idx) = focus_match_idx {
            format!("({}/{total_match_count} matches)", idx + 1)
        } else {
            format!("({total_match_count} matches)")
        })
    } else {
        None
    };
    let title_path = display_file_path(file, false);
    let unresolved_comments = unresolved_comment_count_for_file(
        diff_comments,
        &file.path,
        file.previous_path.as_deref(),
        hide_resolved_comments,
    );
    let ci_annotations =
        ci_annotation_count_for_file(ci_annotation_map, &file.path, file.previous_path.as_deref());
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
    let content_area = ReviewPanel {
        title: None,
        footer: None,
        border_style,
        header: Some((title_line, Style::default().bg(bg_diff_file_header()))),
        subheader: subheader.map(|line| (line, Style::default())),
        search: diff_search_active.then_some(search_line),
    }
    .render(frame, area)
    .content;

    let cols = Layout::horizontal([
        Constraint::Length(gutter_width),
        Constraint::Length(1), // gap between gutter and line numbers
        Constraint::Length(ln_col_width),
        Constraint::Min(0),
    ])
    .split(content_area);
    let gutter_area = cols[0];
    let ln_area = cols[2];
    let code_area = cols[3];

    // Fallback cursor highlight for comment/pending items
    if focused && !cursor_handled && cursor >= pre_scroll && cursor < vis_end {
        let vec_idx = cursor - pre_scroll;
        if vec_idx < items.len() {
            let item = items.remove(vec_idx);
            items.insert(vec_idx, item.style(Style::default().bg(cursor_bg())));
            let ln_item = ln_items.remove(vec_idx);
            ln_items.insert(vec_idx, ln_item.style(Style::default().bg(cursor_bg())));
        }
    }

    // Build gutter bar items (pad with None to match ln_items length)
    while gutter_colors.len() < ln_items.len() {
        gutter_colors.push(None);
    }
    let gutter_items: Vec<ListItem> = gutter_colors
        .iter()
        .enumerate()
        .map(|(vis_offset, color)| {
            let row_idx = pre_scroll + vis_offset;
            let row_cursor = focused && row_idx == cursor;
            let row_selected = sel_range.is_some_and(|(s, e)| row_idx >= s && row_idx <= e);
            match color {
                Some(cell) if row_selected => ListItem::new(Span::styled(
                    cell.bar,
                    Style::default().fg(cell.fg).bg(bg_range_selection()),
                )),
                Some(cell) if row_cursor => ListItem::new(Span::styled(
                    cell.bar,
                    Style::default().fg(cell.fg).bg(if cell.bar == " " {
                        cursor_bg()
                    } else {
                        brighten_color(cell.bg)
                    }),
                )),
                Some(cell) => ListItem::new(Span::styled(
                    cell.bar,
                    Style::default().fg(cell.fg).bg(cell.bg),
                )),
                None if row_selected => {
                    ListItem::new(Span::styled(" ", Style::default().bg(bg_range_selection())))
                }
                None if row_cursor => {
                    ListItem::new(Span::styled(" ", Style::default().bg(cursor_bg())))
                }
                None => ListItem::new(Span::raw(" ")),
            }
        })
        .collect();
    let gap_items: Vec<ListItem> = gutter_colors
        .iter()
        .enumerate()
        .map(|(vis_offset, color)| {
            let row_idx = pre_scroll + vis_offset;
            let row_cursor = focused && row_idx == cursor;
            let row_selected = sel_range.is_some_and(|(s, e)| row_idx >= s && row_idx <= e);
            match color {
                Some(cell) if row_selected => ListItem::new(Span::styled(
                    cell.sign,
                    Style::default().fg(cell.fg).bg(bg_range_selection()),
                )),
                Some(cell) if row_cursor => {
                    let bg = match cell.sign_bg {
                        Some(bg) if cell.sign != " " => brighten_color(bg),
                        _ => cursor_bg(),
                    };
                    ListItem::new(Span::styled(cell.sign, Style::default().fg(cell.fg).bg(bg)))
                }
                Some(cell) => match cell.sign_bg {
                    Some(bg) => {
                        ListItem::new(Span::styled(cell.sign, Style::default().fg(cell.fg).bg(bg)))
                    }
                    None => ListItem::new(Span::raw(cell.sign)),
                },
                None if row_selected => {
                    ListItem::new(Span::styled(" ", Style::default().bg(bg_range_selection())))
                }
                None if row_cursor => {
                    ListItem::new(Span::styled(" ", Style::default().bg(cursor_bg())))
                }
                None => ListItem::new(Span::raw(" ")),
            }
        })
        .collect();

    frame.render_widget(List::new(gutter_items), gutter_area);
    frame.render_widget(List::new(gap_items), cols[1]);
    frame.render_widget(List::new(ln_items), ln_area);
    frame.render_widget(List::new(items), code_area);

    crate::ui::scrollbar::render_diff_overview_scrollbar(
        frame,
        area,
        total_items,
        content_area.height as usize,
        pre_scroll,
        focused,
        &layout.overview_markers,
    );
    if code_wrap_width.is_none() {
        crate::ui::scrollbar::render_horizontal_scroll_indicators(
            frame,
            area,
            diff_h_scroll,
            any_right_overflow,
        );
    }

    let mut maps = layout.maps.clone();
    maps.fold_anchor = Arc::new(fold_anchor_cursor_map);

    // Sticky hunk header: overlay the function name across the full top row
    if let Some(header) = sticky_header
        && show_sticky_header
    {
        let display_name = sticky_breadcrumb.unwrap_or_else(|| hunk_func_name(header));
        if !display_name.is_empty() {
            let sticky_bg = crate::ui::theme::surface_sticky();
            let sticky_area = ratatui::layout::Rect {
                x: content_area.x,
                y: content_area.y,
                width: content_area.width,
                height: 1,
            };
            let sticky_line = Line::from(vec![
                Span::styled(
                    " ↳ ",
                    Style::default().fg(crate::ui::theme::cyan()).bg(sticky_bg),
                ),
                Span::styled(
                    display_name.to_string(),
                    Style::default()
                        .fg(fg_hunk_func())
                        .bg(sticky_bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(sticky_line).style(Style::default().bg(sticky_bg)),
                sticky_area,
            );
        }
    }
    (maps, total_items)
}
