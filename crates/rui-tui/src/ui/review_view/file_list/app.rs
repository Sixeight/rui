use super::*;
use crate::app::App;
use std::rc::Rc;

pub(crate) fn draw_file_list(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    let has_conversation = app.has_conversation_entry();
    let category_view = app.file_list_view_mode() == FileListViewMode::Categories;
    let categories: Rc<Vec<ReviewFileCategory>> = if category_view {
        app.review_file_categories()
    } else {
        Rc::new(Vec::new())
    };
    let (layout, show_dir_headers) = app.cached_file_list_layout();
    let ws_ignore = app.diff_ignore_whitespace();
    let whitespace_counts = if let Some(counts) = app.get_cached_file_list_counts(true) {
        counts
    } else {
        let counts = Arc::new(file_list_counts(app.diff_files(), true));
        app.set_cached_file_list_counts(true, Arc::clone(&counts));
        counts
    };
    let has_whitespace_hunks = if let Some(cached) = app.get_cached_has_whitespace_hunks() {
        cached
    } else {
        let values: Arc<Vec<bool>> = Arc::new(
            app.diff_files()
                .iter()
                .map(|file| {
                    file.hunks
                        .iter()
                        .any(|hunk| hunk_review_hint_label(hunk).is_some())
                })
                .collect(),
        );
        app.set_cached_has_whitespace_hunks(Arc::clone(&values));
        values
    };

    // Pre-compute effective change counts when whitespace filtering is active
    let effective_counts = if ws_ignore {
        Arc::clone(&whitespace_counts)
    } else if let Some(cached) = app.get_cached_file_list_counts(false) {
        cached
    } else {
        let counts = Arc::new(file_list_counts(app.diff_files(), false));
        app.set_cached_file_list_counts(false, Arc::clone(&counts));
        counts
    };

    let search_line = if app.is_search_editing() {
        Some(Line::from(crate::ui::search_input_spans(app)))
    } else if !app.search_query().is_empty() {
        let mut spans = vec![crate::ui::popup::search_prompt_span()];
        spans.extend(crate::ui::popup::input_spans(app.search_query(), None));
        Some(Line::from(spans))
    } else {
        None
    };

    let file_signal = |i: usize| app.file_signal(i);
    let file_changed_since_refresh = |path: &str| app.file_changed_since_refresh(path);
    let file_unresolved_comments = |i: usize| {
        let file = &app.diff_files()[i];
        super::super::helpers::unresolved_comment_count_for_file(
            app.diff_comments(),
            &file.path,
            file.previous_path.as_deref(),
            app.hide_resolved_comments(),
        )
    };
    let file_ci_annotations = |i: usize| {
        let file = &app.diff_files()[i];
        super::super::helpers::ci_annotation_count_for_file(
            app.ci_annotation_map(),
            &file.path,
            file.previous_path.as_deref(),
        )
    };
    let view = FileListView {
        files: app.diff_files(),
        layout,
        categories,
        effective_counts,
        whitespace_counts,
        file_signal: &file_signal,
        file_changed_since_refresh: &file_changed_since_refresh,
        file_unresolved_comments: &file_unresolved_comments,
        file_ci_annotations: &file_ci_annotations,
        focused: app.diff_focus() == DiffFocus::FileList && !app.agent_terminal_focused(),
        has_conversation,
        category_view,
        selected_panel: app.pr_panel_view(),
        selected_file_index: app.diff_file_index(),
        focused_dir: app.focused_dir(),
        show_dir_headers,
        has_whitespace_hunks,
        search_line,
        show_viewed: !app.hide_viewed(),
        sort_label: format!(
            "{}{}",
            app.file_sort_key().label(),
            app.file_sort_dir().icon()
        ),
        view_label: app.file_list_view_mode().label(),
        scroll: app.file_list_scroll(),
    };
    let (scroll, targets) = render_file_list_with_targets(frame, &view, area);
    for (rect, target) in targets {
        app.register_click_region(rect, target);
    }
    app.set_file_list_scroll(scroll);
}
