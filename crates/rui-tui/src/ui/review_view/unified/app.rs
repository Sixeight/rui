use super::*;
use crate::app::App;

pub(crate) fn draw_unified(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    super::super::markdown::set_mermaid_width(area.width);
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
    let comments_version = app.comments_version();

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
        ReviewPanel {
            title: None,
            footer: None,
            border_style,
            header: Some((title_line, Style::default().bg(bg_diff_file_header()))),
            subheader: super::super::helpers::app_diff_context_bar(
                app,
                area.width.saturating_sub(2) as usize,
            )
            .map(|line| (line, Style::default())),
            search: diff_search_active.then(|| diff_search_line(app)),
        }
        .render(frame, area);
    };

    let (annotated, hunk_breadcrumbs) = if app.is_annotation_computing(file_index) {
        app.set_cluster_cursor_rows(Vec::new());
        render_loading_panel(frame);
        // The global footer reports this non-blocking computation.
        return;
    } else {
        let Some(bundle) = app.get_or_compute_cached_annotation_bundle(file_index) else {
            app.set_cluster_cursor_rows(Vec::new());
            render_loading_panel(frame);
            return;
        };
        bundle
    };

    let file_highlights: Arc<super::super::syntax::FileHighlights> =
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

    // Pre-compute visible range to skip expensive syntax highlighting for off-screen lines
    let diff_search_active = app.is_diff_search_editing() || has_search;
    let lock_summary_lines = file
        .lock_file_summary
        .as_ref()
        .map(|s| s.display_line_count())
        .unwrap_or(0);

    // Use cached max line number from DiffFile
    let column_layout = unified_column_layout_with_wrap(file, area.width, app.diff_wrap_lines());
    let gutter_width: u16 = 1;
    let ln_w = column_layout.ln_w;
    let ln_col_width = column_layout.ln_col_width;
    let dual_ln = column_layout.dual_ln;
    let comment_wrap_width = column_layout.comment_wrap_width;
    let code_wrap_width = column_layout.code_wrap_width;
    let expanded = app.expanded_ranges();

    let view = UnifiedView {
        files,
        file_index,
        syntax,
        syntax_context: app,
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
        subheader: super::super::helpers::app_diff_context_bar(
            app,
            area.width.saturating_sub(2) as usize,
        ),
        search_line: diff_search_line(app),
        focused,
        diff_scroll: app.diff_scroll(),
        diff_h_scroll: app.diff_h_scroll(),
        diff_cursor: app.diff_cursor(),
        comment_selection_anchor: app.comment_selection_anchor(),
        expanded_ranges: expanded,
        adaptive_fold_expanded: app.adaptive_fold_expanded(),
        indent_fold_expanded: app.indent_fold_expanded(),
        density_mode: app.density_mode(),
        density_fold_expanded: app.density_fold_expanded(),
        moved_code: app.moved_code(),
        diff_ignore_whitespace: app.diff_ignore_whitespace(),
        show_whitespace: app.show_whitespace(),
        line_length_indicator: app.line_length_indicator(),
        diff_comments: app.diff_comments(),
        hide_resolved_comments: app.hide_resolved_comments(),
        ci_annotation_map: app.ci_annotation_map(),
        lock_summary_lines,
        lockfile_raw_mode: app.lockfile_raw_mode(),
        dual_ln,
        ln_w,
        ln_col_width,
        gutter_width,
        comment_wrap_width,
        code_wrap_width,
    };
    let (maps, total_items) = render_unified(frame, view, area);
    if app
        .get_cached_unified_total(
            file_index,
            app.hide_resolved_comments(),
            app.show_line_comments(),
            app.diff_ignore_whitespace(),
            comment_wrap_width,
            code_wrap_width,
        )
        .is_none()
    {
        let expanded_extra: usize = expanded
            .iter()
            .filter(|((fi, _), _)| *fi == file_index)
            .map(|(_, lines)| expanded_context_row_count(lines, code_wrap_width))
            .sum();
        app.set_cached_unified_total(
            file_index,
            app.hide_resolved_comments(),
            app.show_line_comments(),
            app.diff_ignore_whitespace(),
            comment_wrap_width,
            code_wrap_width,
            total_items.saturating_sub(expanded_extra),
        );
    }
    app.restore_diff_cursor_maps(&maps);
}
