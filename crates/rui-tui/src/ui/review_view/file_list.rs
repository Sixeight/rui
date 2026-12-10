mod app;
pub(super) use app::draw_file_list;

use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem},
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::types::{
    DiffFile, DiffFocus, DiffLine, FileListLayoutItem, FileListViewMode, PrPanelView,
    ReviewFileCategory, filter_whitespace_hunks,
};

use super::helpers::{display_file_path, hunk_review_hint_label, truncate_path, truncate_str};
use super::syntax::{
    bg_changed_since_refresh, fg_diff_file_path, fg_panel_separator, review_border,
};
use crate::ui::popup::selection_scroll_offset;

#[cfg(test)]
fn shared_dir_prefix_segments<'a>(dirs: impl IntoIterator<Item = &'a str>) -> usize {
    let dirs: Vec<Vec<&str>> = dirs
        .into_iter()
        .filter(|dir| !dir.is_empty())
        .map(|dir| dir.split('/').collect())
        .collect();

    if dirs.len() < 2 {
        return 0;
    }

    let Some(first) = dirs.first() else {
        return 0;
    };
    let mut prefix_len = first.len();
    for parts in dirs.iter().skip(1) {
        prefix_len = prefix_len.min(parts.len());
        for idx in 0..prefix_len {
            if first[idx] != parts[idx] {
                prefix_len = idx;
                break;
            }
        }
    }

    prefix_len
}

fn abbreviated_dir_label(dir: &str, prefix_segments: usize) -> String {
    if dir.is_empty() {
        return ".".to_string();
    }

    let parts: Vec<&str> = dir.split('/').collect();
    if prefix_segments >= parts.len() {
        return ".".to_string();
    }

    format!("{}/", parts[prefix_segments..].join("/"))
}

#[cfg(test)]
fn displayed_dir_prefix_segments<'a>(
    visible_dirs: impl IntoIterator<Item = &'a str>,
    collapsed_dirs: impl IntoIterator<Item = &'a str>,
) -> usize {
    let mut dirs: Vec<&str> = visible_dirs
        .into_iter()
        .filter(|dir| !dir.is_empty())
        .collect();
    for dir in collapsed_dirs {
        if !dir.is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    shared_dir_prefix_segments(dirs)
}

fn displayed_dirs<'a>(
    visible_dirs: impl IntoIterator<Item = &'a str>,
    collapsed_dirs: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let mut dirs: Vec<String> = visible_dirs
        .into_iter()
        .chain(collapsed_dirs)
        .filter(|dir| !dir.is_empty())
        .map(str::to_string)
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

fn displayed_dir_group_segments<'a>(
    visible_dirs: impl IntoIterator<Item = &'a str>,
    collapsed_dirs: impl IntoIterator<Item = &'a str>,
) -> std::collections::HashMap<String, usize> {
    let dirs = displayed_dirs(visible_dirs, collapsed_dirs);
    let mut grouped = std::collections::HashMap::new();
    let mut clusters: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for dir in dirs {
        let cluster_key = dir.split('/').next().unwrap_or("").to_string();
        clusters.entry(cluster_key).or_default().push(dir);
    }

    for cluster_dirs in clusters.into_values() {
        let max_depth = cluster_dirs
            .iter()
            .map(|dir| dir.split('/').count().saturating_sub(1))
            .max()
            .unwrap_or(0);
        let mut group_segments = usize::from(cluster_dirs.len() == 1 && max_depth > 0);

        for depth in 1..=max_depth {
            let mut counts: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();
            for dir in &cluster_dirs {
                let parts: Vec<&str> = dir.split('/').collect();
                if parts.len() <= depth {
                    continue;
                }
                counts
                    .entry(parts[..depth].join("/"))
                    .and_modify(|count| *count += 1)
                    .or_insert(1);
            }

            if !counts.is_empty() && counts.values().all(|count| *count >= 2) {
                group_segments = depth;
            }
        }

        for dir in cluster_dirs {
            if dir.split('/').count() > group_segments && group_segments > 0 {
                grouped.insert(dir, group_segments);
            }
        }
    }

    grouped
}

fn dir_group_label(dir: &str, prefix_segments: usize) -> Option<String> {
    if dir.is_empty() || prefix_segments == 0 {
        return None;
    }

    let parts: Vec<&str> = dir.split('/').collect();
    if prefix_segments > parts.len() {
        return None;
    }

    Some(format!("{}/", parts[..prefix_segments].join("/")))
}

fn category_header_line(
    category: ReviewFileCategory,
    (added, removed): (usize, usize),
    width: usize,
) -> Line<'static> {
    let label = format!("  {}", category.label());
    let added_text = format!(" +{added}");
    let removed_text = format!(" -{removed}");
    let used = [&label, &added_text, &removed_text]
        .iter()
        .map(|text| super::helpers::display_width(text))
        .sum::<usize>()
        + 1;
    let rule = "─".repeat(width.saturating_sub(used));
    let header_style = Style::default()
        .fg(fg_diff_file_path())
        .add_modifier(Modifier::BOLD);
    let rule_style = Style::default().fg(fg_panel_separator());

    Line::from(vec![
        Span::styled(label, header_style),
        Span::styled(added_text, Style::default().fg(crate::ui::theme::green())),
        Span::styled(removed_text, Style::default().fg(crate::ui::theme::red())),
        Span::styled(" ", header_style),
        Span::styled(rule, rule_style),
    ])
}

/// Non-file rows of the tree: language headers, top-level groups, directories.
fn fg_tree_group() -> Color {
    crate::ui::theme::tree_group()
}

fn language_header_line(language: &'static str, width: usize) -> Line<'static> {
    let label = format!("  {language} ");
    let rule = "─".repeat(width.saturating_sub(super::helpers::display_width(&label)));

    Line::from(vec![
        Span::styled(label, Style::default().fg(fg_tree_group())),
        Span::styled(rule, Style::default().fg(fg_panel_separator())),
    ])
}

fn file_list_counts(files: &[DiffFile], ignore_whitespace: bool) -> Vec<(usize, usize)> {
    if ignore_whitespace {
        files
            .iter()
            .map(|file| {
                let filtered = filter_whitespace_hunks(&file.hunks);
                let a = filtered
                    .iter()
                    .flat_map(|h| &h.lines)
                    .filter(|l| matches!(l, DiffLine::Added(_)))
                    .count();
                let r = filtered
                    .iter()
                    .flat_map(|h| &h.lines)
                    .filter(|l| matches!(l, DiffLine::Removed(_)))
                    .count();
                (a, r)
            })
            .collect()
    } else {
        files
            .iter()
            .map(|file| (file.added_count(), file.removed_count()))
            .collect()
    }
}

#[derive(Default)]
struct DirectoryTotals {
    total: (usize, usize),
    categories: [(usize, usize); 4],
}

impl DirectoryTotals {
    fn category_index(category: ReviewFileCategory) -> usize {
        match category {
            ReviewFileCategory::Implementation => 0,
            ReviewFileCategory::Tests => 1,
            ReviewFileCategory::GitHub => 2,
            ReviewFileCategory::Other => 3,
        }
    }

    fn for_category(&self, category: ReviewFileCategory) -> (usize, usize) {
        self.categories[Self::category_index(category)]
    }
}

fn category_totals(
    dir_totals: &HashMap<String, DirectoryTotals>,
    category: ReviewFileCategory,
) -> (usize, usize) {
    dir_totals
        .values()
        .map(|totals| totals.for_category(category))
        .fold((0, 0), |(added, removed), (a, r)| (added + a, removed + r))
}

fn directory_totals(
    files: &[DiffFile],
    counts: &[(usize, usize)],
    categories: &[ReviewFileCategory],
) -> HashMap<String, DirectoryTotals> {
    let mut totals: HashMap<String, DirectoryTotals> = HashMap::new();
    for (index, file) in files.iter().enumerate() {
        let dir = file.path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let entry = match totals.get_mut(dir) {
            Some(entry) => entry,
            None => totals.entry(dir.to_string()).or_default(),
        };
        let (added, removed) = counts[index];
        entry.total.0 += added;
        entry.total.1 += removed;
        if let Some(category) = categories.get(index) {
            let category_total = &mut entry.categories[DirectoryTotals::category_index(*category)];
            category_total.0 += added;
            category_total.1 += removed;
        }
    }
    totals
}

struct FileListDerivedCache {
    layout: Rc<Vec<FileListLayoutItem>>,
    effective_counts: Arc<Vec<(usize, usize)>>,
    whitespace_counts: Arc<Vec<(usize, usize)>>,
    has_whitespace_hunks: Arc<Vec<bool>>,
    categories: Rc<Vec<ReviewFileCategory>>,
    category_view: bool,
    files_len: usize,
    dir_totals: Rc<HashMap<String, DirectoryTotals>>,
    dir_group_segments: Rc<HashMap<String, usize>>,
    whitespace_only_count: usize,
}

thread_local! {
    static FILE_LIST_DERIVED_CACHE: RefCell<Option<FileListDerivedCache>> = const { RefCell::new(None) };
}

struct FileListDerived {
    dir_totals: Rc<HashMap<String, DirectoryTotals>>,
    dir_group_segments: Rc<HashMap<String, usize>>,
    whitespace_only_count: usize,
}

fn cached_file_list_derived(view: &FileListView<'_>) -> FileListDerived {
    FILE_LIST_DERIVED_CACHE.with(|cell| {
        if let Some(cached) = cell.borrow().as_ref()
            && Rc::ptr_eq(&cached.layout, &view.layout)
            && Arc::ptr_eq(&cached.effective_counts, &view.effective_counts)
            && Arc::ptr_eq(&cached.whitespace_counts, &view.whitespace_counts)
            && Arc::ptr_eq(&cached.has_whitespace_hunks, &view.has_whitespace_hunks)
            && Rc::ptr_eq(&cached.categories, &view.categories)
            && cached.category_view == view.category_view
            && cached.files_len == view.files.len()
        {
            return FileListDerived {
                dir_totals: Rc::clone(&cached.dir_totals),
                dir_group_segments: Rc::clone(&cached.dir_group_segments),
                whitespace_only_count: cached.whitespace_only_count,
            };
        }

        let dir_totals = Rc::new(directory_totals(
            view.files,
            &view.effective_counts,
            &view.categories,
        ));
        let dir_group_segments = Rc::new(displayed_dir_group_segments(
            layout_directory_paths(&view.layout, false),
            layout_directory_paths(&view.layout, true),
        ));
        let whitespace_only_count = whitespace_only_file_count(
            view.files,
            &view.whitespace_counts,
            &view.has_whitespace_hunks,
        );
        *cell.borrow_mut() = Some(FileListDerivedCache {
            layout: Rc::clone(&view.layout),
            effective_counts: Arc::clone(&view.effective_counts),
            whitespace_counts: Arc::clone(&view.whitespace_counts),
            has_whitespace_hunks: Arc::clone(&view.has_whitespace_hunks),
            categories: Rc::clone(&view.categories),
            category_view: view.category_view,
            files_len: view.files.len(),
            dir_totals: Rc::clone(&dir_totals),
            dir_group_segments: Rc::clone(&dir_group_segments),
            whitespace_only_count,
        });
        FileListDerived {
            dir_totals,
            dir_group_segments,
            whitespace_only_count,
        }
    })
}

fn file_review_hint_label(
    file: &DiffFile,
    whitespace_count: (usize, usize),
    has_whitespace_hunk: bool,
) -> Option<&'static str> {
    if !file.generated && file.change_count() > 0 && whitespace_count == (0, 0) {
        Some("ws")
    } else if !file.generated && has_whitespace_hunk {
        Some("mixed-ws")
    } else {
        None
    }
}

fn file_hint_label(
    whitespace_label: Option<&'static str>,
    mechanical_label: Option<&'static str>,
) -> Option<&'static str> {
    match whitespace_label {
        Some("ws") => whitespace_label,
        _ => mechanical_label.or(whitespace_label),
    }
}

fn file_status_badge(status: &str) -> Option<(&'static str, Color)> {
    match status {
        "removed" => Some(("D", crate::ui::theme::red())),
        "added" => Some(("A", crate::ui::theme::green())),
        "renamed" => Some(("R", crate::ui::theme::cyan())),
        _ => None,
    }
}

fn file_list_selected_bg(focused: bool) -> Color {
    if focused {
        crate::ui::theme::selected_row_bg()
    } else {
        crate::ui::theme::selected_row_bg_unfocused()
    }
}

fn viewed_progress_bar_spans(viewed: usize, total: usize, width: usize) -> Vec<Span<'static>> {
    if total == 0 || width == 0 {
        return Vec::new();
    }
    let filled = if viewed >= total {
        width
    } else if viewed == 0 {
        0
    } else {
        ((viewed.saturating_mul(width)) / total).max(1).min(width)
    };
    let remaining = width.saturating_sub(filled);
    let fill_color = if viewed >= total {
        crate::ui::theme::green()
    } else {
        crate::ui::theme::cyan()
    };
    let mut spans = vec![Span::raw(" ")];
    if filled > 0 {
        spans.push(Span::styled(
            "━".repeat(filled),
            Style::default().fg(fill_color),
        ));
    }
    if remaining > 0 {
        spans.push(Span::styled(
            "─".repeat(remaining),
            Style::default().fg(crate::ui::theme::border()),
        ));
    }
    spans
}

fn file_list_file_style(file: &DiffFile, selected: bool, low_signal: bool) -> Style {
    if selected && low_signal {
        Style::default()
            .fg(crate::ui::theme::dark_gray())
            .add_modifier(Modifier::BOLD)
    } else if selected {
        Style::default()
            .fg(crate::ui::theme::yellow())
            .add_modifier(Modifier::BOLD)
    } else if file.viewed || file.generated || low_signal {
        Style::default().fg(crate::ui::theme::dark_gray())
    } else {
        Style::default().fg(crate::ui::theme::gray())
    }
}

fn whitespace_only_file_count(
    files: &[DiffFile],
    whitespace_counts: &[(usize, usize)],
    has_whitespace_hunks: &[bool],
) -> usize {
    files
        .iter()
        .zip(whitespace_counts.iter().copied())
        .zip(has_whitespace_hunks.iter().copied())
        .filter(|((file, count), has_whitespace_hunk)| {
            file_review_hint_label(file, *count, *has_whitespace_hunk) == Some("ws")
        })
        .count()
}

fn fit_file_list_title_spans(
    mut spans: Vec<Span<'static>>,
    max_width: usize,
) -> Vec<Span<'static>> {
    while spans
        .iter()
        .map(|span| super::helpers::display_width(span.content.as_ref()))
        .sum::<usize>()
        > max_width
    {
        let Some(field_start) = spans
            .iter()
            .rposition(|span| span.content == crate::ui::theme::VERTICAL_SEPARATOR)
        else {
            break;
        };
        spans.truncate(field_start);
    }
    spans
}

fn layout_directory_paths(
    layout: &[FileListLayoutItem],
    collapsed: bool,
) -> impl Iterator<Item = &str> {
    layout.iter().filter_map(move |item| match item {
        FileListLayoutItem::Directory {
            path,
            collapsed: item_collapsed,
            ..
        } if *item_collapsed == collapsed => Some(path.as_str()),
        FileListLayoutItem::Category(_)
        | FileListLayoutItem::Language(_)
        | FileListLayoutItem::Directory { .. }
        | FileListLayoutItem::File(_) => None,
    })
}

struct FileListView<'a> {
    files: &'a [DiffFile],
    layout: Rc<Vec<FileListLayoutItem>>,
    categories: Rc<Vec<ReviewFileCategory>>,
    effective_counts: Arc<Vec<(usize, usize)>>,
    whitespace_counts: Arc<Vec<(usize, usize)>>,
    file_signal: &'a dyn Fn(usize) -> crate::pipeline::density::FileSignal,
    file_changed_since_refresh: &'a dyn Fn(&str) -> bool,
    file_unresolved_comments: &'a dyn Fn(usize) -> usize,
    file_ci_annotations: &'a dyn Fn(usize) -> usize,
    focused: bool,
    has_conversation: bool,
    category_view: bool,
    selected_panel: PrPanelView,
    selected_file_index: usize,
    focused_dir: Option<&'a str>,
    show_dir_headers: bool,
    has_whitespace_hunks: Arc<Vec<bool>>,
    search_line: Option<Line<'static>>,
    show_viewed: bool,
    sort_label: String,
    view_label: &'static str,
    scroll: usize,
}

enum FileListRow<'a> {
    Conversation,
    Separator,
    Category(ReviewFileCategory),
    Language(&'static str),
    Group(String),
    Directory {
        path: &'a str,
        collapsed: bool,
        category: Option<ReviewFileCategory>,
        selected: bool,
    },
    File(usize),
    Blank,
    Footer(String),
}

fn render_file_list_row(
    row: FileListRow<'_>,
    view: &FileListView<'_>,
    width: u16,
    dir_totals: &HashMap<String, DirectoryTotals>,
    dir_group_segments: &HashMap<String, usize>,
) -> ListItem<'static> {
    match row {
        FileListRow::Conversation => {
            let selected = view.selected_panel == PrPanelView::Conversation;
            let indicator = crate::ui::popup::selection_marker(selected);
            let style = if selected {
                Style::default()
                    .fg(crate::ui::theme::yellow())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(crate::ui::theme::link())
            };
            let indicator_style = if selected {
                crate::ui::theme::selection_cursor_style()
            } else {
                style
            };
            let spans = vec![
                Span::raw("  "),
                Span::styled(indicator, indicator_style),
                Span::styled(
                    format!("{}Overview", crate::ui::icons::conversation_marker()),
                    style,
                ),
            ];
            let item = ListItem::new(Line::from(spans));
            if selected {
                item.style(Style::default().bg(file_list_selected_bg(view.focused)))
            } else {
                item
            }
        }
        FileListRow::Separator => {
            let sep = "─".repeat(width.saturating_sub(4) as usize);
            ListItem::new(Line::from(Span::styled(
                format!("  {sep}"),
                Style::default().fg(fg_panel_separator()),
            )))
        }
        FileListRow::Category(category) => ListItem::new(category_header_line(
            category,
            category_totals(dir_totals, category),
            width.saturating_sub(2) as usize,
        )),
        FileListRow::Language(language) => ListItem::new(language_header_line(
            language,
            width.saturating_sub(2) as usize,
        )),
        FileListRow::Group(label) => {
            let label = label.trim_end_matches('/');
            let max_label_len = (width as usize).saturating_sub(5);
            let display_label = if super::helpers::display_width(label) > max_label_len {
                truncate_path(label, max_label_len)
            } else {
                label.to_string()
            };
            ListItem::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    crate::ui::icons::folder_group_marker(),
                    Style::default().fg(fg_tree_group()),
                ),
                Span::styled(
                    display_label,
                    Style::default()
                        .fg(fg_tree_group())
                        .add_modifier(Modifier::BOLD),
                ),
            ]))
        }
        FileListRow::Directory {
            path,
            collapsed,
            category,
            selected,
        } => {
            let arrow = crate::ui::icons::group_chevron(collapsed);
            let indicator = crate::ui::popup::selection_marker(selected);
            let dir_label =
                abbreviated_dir_label(path, dir_group_segments.get(path).copied().unwrap_or(0));
            let group_indent = if dir_group_segments.contains_key(path) {
                "  "
            } else {
                ""
            };
            let (dir_added, dir_removed) = dir_totals
                .get(path)
                .map(|totals| {
                    category.map_or(totals.total, |category| totals.for_category(category))
                })
                .unwrap_or_default();
            let dir_style = if selected {
                Style::default()
                    .fg(crate::ui::theme::yellow())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(fg_tree_group())
            };
            let stats_str = format!(" +{dir_added} -{dir_removed}");
            let fixed_len = super::helpers::display_width(group_indent)
                + 2
                + 2
                + super::helpers::display_width(&stats_str)
                + 2;
            let max_dir_len = (width as usize).saturating_sub(fixed_len);
            let display_dir = if super::helpers::display_width(&dir_label) > max_dir_len {
                truncate_path(&dir_label, max_dir_len)
            } else {
                dir_label
            };
            let indicator_style = if selected {
                crate::ui::theme::selection_cursor_style()
            } else {
                dir_style
            };
            let item = ListItem::new(Line::from(vec![
                Span::raw(group_indent),
                Span::styled(indicator, indicator_style),
                Span::styled(format!("{arrow} {display_dir}"), dir_style),
                Span::styled(
                    format!(" +{dir_added}"),
                    Style::default().fg(crate::ui::theme::green()),
                ),
                Span::styled(
                    format!(" -{dir_removed}"),
                    Style::default().fg(crate::ui::theme::red()),
                ),
            ]));
            if selected {
                item.style(Style::default().bg(file_list_selected_bg(view.focused)))
            } else {
                item
            }
        }
        FileListRow::File(i) => {
            let file = &view.files[i];
            let selected =
                view.selected_panel == PrPanelView::None && i == view.selected_file_index;
            let viewed_mark = if file.viewed {
                crate::ui::icons::check_marker()
            } else {
                "  "
            };
            let indicator = crate::ui::popup::selection_marker(selected);
            let (added, removed) = view.effective_counts[i];
            let unresolved = (view.file_unresolved_comments)(i);
            let ci_count = (view.file_ci_annotations)(i);
            let signal = (view.file_signal)(i);
            let mechanical_label = signal.mechanical_label();
            let review_hint_label = file_hint_label(
                file_review_hint_label(
                    file,
                    view.whitespace_counts[i],
                    view.has_whitespace_hunks[i],
                ),
                mechanical_label,
            );
            let review_hint_len = review_hint_label
                .map(|label| super::helpers::display_width(&format!(" [{label}]")))
                .unwrap_or(0);
            let generated_len = if file.generated {
                super::helpers::display_width(" [gen]")
            } else {
                0
            };
            let status_badge = file_status_badge(&file.status);
            let status_badge_len = status_badge
                .map(|(label, _)| super::helpers::display_width(&format!(" {label}")))
                .unwrap_or(0);
            let unresolved_badge = (unresolved > 0).then(|| {
                format!(
                    " {}{unresolved}",
                    crate::ui::icons::unresolved_comment_symbol()
                )
            });
            let unresolved_len = unresolved_badge
                .as_deref()
                .map_or(0, super::helpers::display_width);
            let ci_badge = (ci_count > 0).then(|| {
                format!(
                    " {}{ci_count}",
                    crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Failure)
                )
            });
            let ci_len = ci_badge.as_deref().map_or(0, super::helpers::display_width);
            let stats_len = if added > 0 || removed > 0 {
                super::helpers::display_width(&format!(" +{added} -{removed}"))
            } else {
                0
            };
            let indent = if view.show_dir_headers { "  " } else { "" };
            let indent_w = super::helpers::display_width(indent) as u16;
            let max_name_len = width.saturating_sub(
                9 + indent_w
                    + review_hint_len as u16
                    + generated_len as u16
                    + status_badge_len as u16
                    + unresolved_len as u16
                    + ci_len as u16
                    + stats_len as u16,
            ) as usize;
            let display_path = display_file_path(file, view.show_dir_headers);
            let name = if super::helpers::display_width(&display_path) > max_name_len {
                truncate_str(&display_path, max_name_len)
            } else {
                display_path
            };
            let style = file_list_file_style(
                file,
                selected,
                signal.is_low_signal() || mechanical_label.is_some(),
            );
            let viewed_style = if file.viewed {
                Style::default().fg(crate::ui::theme::green())
            } else {
                style
            };
            let indicator_style = if selected {
                crate::ui::theme::selection_cursor_style()
            } else {
                style
            };
            let mut spans = vec![
                Span::raw(indent),
                Span::styled(viewed_mark, viewed_style),
                Span::styled(indicator, indicator_style),
                Span::styled(name, style),
            ];
            if file.generated {
                spans.push(Span::styled(
                    " [gen]",
                    Style::default().fg(crate::ui::theme::dark_gray()),
                ));
            }
            if let Some(label) = review_hint_label {
                spans.push(Span::styled(
                    format!(" [{label}]"),
                    Style::default().fg(crate::ui::theme::dark_gray()),
                ));
            }
            if let Some((label, color)) = status_badge {
                spans.push(Span::styled(
                    format!(" {label}"),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ));
            }
            if let Some(badge) = unresolved_badge {
                spans.push(Span::styled(
                    badge,
                    Style::default()
                        .fg(super::syntax::fg_comment_header())
                        .add_modifier(Modifier::BOLD),
                ));
            }
            if let Some(badge) = ci_badge {
                spans.push(Span::styled(
                    badge,
                    Style::default()
                        .fg(crate::ui::theme::red())
                        .add_modifier(Modifier::BOLD),
                ));
            }
            if added > 0 || removed > 0 {
                spans.push(Span::styled(
                    format!(" +{added}"),
                    Style::default().fg(crate::ui::theme::green()),
                ));
                spans.push(Span::styled(
                    format!(" -{removed}"),
                    Style::default().fg(crate::ui::theme::red()),
                ));
            }
            let item = ListItem::new(Line::from(spans));
            if selected {
                item.style(Style::default().bg(file_list_selected_bg(view.focused)))
            } else if (view.file_changed_since_refresh)(&file.path) {
                item.style(Style::default().bg(bg_changed_since_refresh()))
            } else {
                item
            }
        }
        FileListRow::Blank => ListItem::new(Line::default()),
        FileListRow::Footer(label) => ListItem::new(
            Line::from(Span::styled(
                label,
                Style::default().fg(crate::ui::theme::dark_gray()),
            ))
            .centered(),
        ),
    }
}

#[cfg(test)]
fn render_file_list(
    frame: &mut Frame,
    view: &FileListView<'_>,
    area: ratatui::layout::Rect,
) -> usize {
    render_file_list_with_targets(frame, view, area).0
}

fn render_file_list_with_targets(
    frame: &mut Frame,
    view: &FileListView<'_>,
    area: ratatui::layout::Rect,
) -> (
    usize,
    Vec<(ratatui::layout::Rect, crate::app::screen_links::ClickTarget)>,
) {
    let border_style = review_border(view.focused);
    let files = view.files;
    let layout = view.layout.as_slice();
    let has_conversation = view.has_conversation;
    let category_view = view.category_view;
    let mut selected_item_pos: Option<usize> = None;

    let FileListDerived {
        dir_totals,
        dir_group_segments,
        whitespace_only_count,
    } = cached_file_list_derived(view);

    let mut rows = Vec::with_capacity(layout.len() + 4);
    if has_conversation {
        if view.selected_panel == PrPanelView::Conversation {
            selected_item_pos = Some(rows.len());
        }
        rows.push(FileListRow::Conversation);
        rows.push(FileListRow::Separator);
    }

    let mut last_group_label: Option<String> = None;
    for layout_item in layout {
        match layout_item {
            FileListLayoutItem::Category(category) => rows.push(FileListRow::Category(*category)),
            FileListLayoutItem::Language(language) => rows.push(FileListRow::Language(language)),
            FileListLayoutItem::Directory {
                path,
                collapsed,
                category,
            } => {
                let show_group_label = !(category_view && *collapsed && category.is_none());
                if show_group_label {
                    let group_label =
                        dir_group_label(path, dir_group_segments.get(path).copied().unwrap_or(0));
                    if group_label != last_group_label {
                        if let Some(label) = group_label.as_ref() {
                            rows.push(FileListRow::Group(label.clone()));
                        }
                        last_group_label = group_label;
                    }
                }
                let focused_category = if category.is_some() {
                    view.categories.get(view.selected_file_index).copied()
                } else {
                    None
                };
                let selected = view.focused_dir == Some(path.as_str())
                    && category.is_none_or(|category| focused_category == Some(category));
                if selected {
                    selected_item_pos = Some(rows.len());
                }
                rows.push(FileListRow::Directory {
                    path,
                    collapsed: *collapsed,
                    category: *category,
                    selected,
                });
            }
            FileListLayoutItem::File(index) => {
                if view.selected_panel == PrPanelView::None && *index == view.selected_file_index {
                    selected_item_pos = Some(rows.len());
                }
                rows.push(FileListRow::File(*index));
            }
        }
    }

    let search_active = view.search_line.is_some();
    let viewed_count = files.iter().filter(|f| f.viewed && !f.generated).count();
    let total = files.iter().filter(|f| !f.generated).count();

    let count_title = if area.width < 30 {
        format!("{viewed_count}/{total}")
    } else {
        format!("Files {viewed_count}/{total}")
    };
    let mut title_spans = vec![Span::raw(count_title)];
    if total > 0 && area.width >= 26 {
        let bar_width = if area.width >= 34 { 6 } else { 4 };
        title_spans.extend(viewed_progress_bar_spans(viewed_count, total, bar_width));
    }
    if total > 0 && viewed_count == total {
        title_spans.push(Span::styled(
            format!(
                " {}",
                crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Success)
            ),
            Style::default()
                .fg(crate::ui::theme::green())
                .add_modifier(Modifier::BOLD),
        ));
    }
    let generated_count = files.iter().filter(|f| f.generated).count();
    if whitespace_only_count > 0 {
        title_spans.extend(crate::ui::title_field(
            "ws-only",
            [(
                whitespace_only_count.to_string(),
                crate::ui::theme::dark_gray(),
            )],
        ));
    }
    title_spans.extend(crate::ui::title_field(
        "sort",
        [(view.sort_label.clone(), crate::ui::theme::dark_gray())],
    ));
    if category_view {
        title_spans.extend(crate::ui::title_field(
            "view",
            [(view.view_label.to_string(), crate::ui::theme::link())],
        ));
    }
    // Pad the title like popup titles, unless the padding would cost a field.
    let title_width = area.width.saturating_sub(2) as usize;
    let unpadded = fit_file_list_title_spans(title_spans.clone(), title_width);
    let padded = fit_file_list_title_spans(title_spans, title_width.saturating_sub(2));
    let title_spans = if padded.len() == unpadded.len() {
        let mut spans = vec![Span::raw(" ")];
        spans.extend(padded);
        spans.push(Span::raw(" "));
        spans
    } else {
        unpadded
    };

    let items_area = super::panel::ReviewPanel {
        title: Some(Line::from(title_spans)),
        footer: None,
        border_style,
        header: None,
        subheader: None,
        search: search_active.then(|| view.search_line.clone().unwrap_or_default()),
    }
    .render(frame, area)
    .content;

    let hidden_viewed = if !view.show_viewed { viewed_count } else { 0 };
    if hidden_viewed > 0 || generated_count > 0 {
        rows.push(FileListRow::Blank);
        let mut footer_parts: Vec<String> = Vec::new();
        if hidden_viewed > 0 {
            footer_parts.push(format!("{hidden_viewed} viewed"));
        }
        if generated_count > 0 {
            footer_parts.push(format!("{generated_count} generated"));
        }
        rows.push(FileListRow::Footer(footer_parts.join(" · ")));
    }

    let visible_pos = selected_item_pos.unwrap_or(0);

    let total_rows = rows.len();
    let visible_height = items_area.height as usize;
    let file_scroll = selection_scroll_offset(view.scroll, visible_pos, total_rows, visible_height);

    let mut click_targets = Vec::new();
    let visible_items: Vec<ListItem> = rows
        .into_iter()
        .skip(file_scroll)
        .take(visible_height)
        .enumerate()
        .map(|(offset, row)| {
            let row_rect = ratatui::layout::Rect::new(
                items_area.x,
                items_area.y + offset as u16,
                items_area.width,
                1,
            );
            match &row {
                FileListRow::Conversation => click_targets.push((
                    row_rect,
                    crate::app::screen_links::ClickTarget::FileListConversation,
                )),
                FileListRow::Directory { path, .. } => click_targets.push((
                    row_rect,
                    crate::app::screen_links::ClickTarget::FileListDirectory((*path).to_string()),
                )),
                FileListRow::File(index) => click_targets.push((
                    row_rect,
                    crate::app::screen_links::ClickTarget::FileListFile(*index),
                )),
                _ => {}
            }
            render_file_list_row(row, view, area.width, &dir_totals, &dir_group_segments)
        })
        .collect();

    let list = List::new(visible_items);
    frame.render_widget(list, items_area);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        area,
        total_rows,
        visible_height,
        file_scroll,
        view.focused,
    );
    (file_scroll, click_targets)
}

#[cfg(test)]
mod tests {
    use super::{
        abbreviated_dir_label, displayed_dir_group_segments, displayed_dir_prefix_segments,
        draw_file_list, file_hint_label, file_list_counts, file_list_file_style,
        file_review_hint_label, fit_file_list_title_spans, shared_dir_prefix_segments,
        whitespace_only_file_count,
    };
    use crate::app::App;
    use crate::types::{DiffFile, PrPanelView};

    #[test]
    #[ignore = "manual rendering benchmark"]
    fn measure_large_file_list_draw() {
        use ratatui::{Terminal, backend::TestBackend};
        use std::time::Instant;

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(
            (0..2_000)
                .map(|i| {
                    let path = format!("src/file_{i:04}.rs");
                    DiffFile::from_status(&path, "modified")
                })
                .collect(),
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 25)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();
        let mut samples = Vec::new();
        for _ in 0..30 {
            let start = Instant::now();
            terminal
                .draw(|frame| draw_file_list(frame, &app, frame.area()))
                .unwrap();
            samples.push(start.elapsed());
        }
        samples.sort();
        eprintln!("median draw: {:?}", samples[samples.len() / 2]);
    }

    #[test]
    fn directory_totals_include_all_files_and_scope_categories() {
        use super::directory_totals;
        use crate::types::ReviewFileCategory;

        let files = vec![
            DiffFile::from_status("app/main.rs", "modified"),
            DiffFile::from_status("app/main_test.rs", "modified"),
            DiffFile::from_status("docs/readme.md", "modified"),
        ];
        let categories = vec![
            ReviewFileCategory::Implementation,
            ReviewFileCategory::Tests,
            ReviewFileCategory::Other,
        ];
        let totals = directory_totals(&files, &[(2, 1), (3, 4), (5, 6)], &categories);

        assert_eq!(totals["app"].total, (5, 5));
        assert_eq!(
            totals["app"].for_category(ReviewFileCategory::Implementation),
            (2, 1)
        );
        assert_eq!(
            totals["app"].for_category(ReviewFileCategory::Tests),
            (3, 4)
        );
        assert_eq!(totals["docs"].total, (5, 6));
    }

    #[test]
    fn viewed_progress_bar_reflects_completion_ratio() {
        let half = super::viewed_progress_bar_spans(2, 4, 6);
        let half_text: String = half.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(half_text, " ━━━───");
        assert_eq!(half[1].style.fg, Some(crate::ui::theme::cyan()));

        let full = super::viewed_progress_bar_spans(4, 4, 6);
        let full_text: String = full.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(full_text, " ━━━━━━");
        assert_eq!(full[1].style.fg, Some(crate::ui::theme::green()));

        assert!(super::viewed_progress_bar_spans(0, 0, 6).is_empty());
    }

    #[test]
    fn file_list_highlights_selected_row_and_shows_comment_and_ci_badges() {
        use super::{FileListLayoutItem, FileListView, render_file_list};
        use ratatui::{Terminal, backend::TestBackend};
        use std::rc::Rc;
        use std::sync::Arc;

        let files = vec![DiffFile::from_status("src/main.rs", "added")];
        let view = FileListView {
            files: &files,
            layout: Rc::new(vec![FileListLayoutItem::File(0)]),
            categories: Rc::new(Vec::new()),
            effective_counts: Arc::new(vec![(5, 0)]),
            whitespace_counts: Arc::new(vec![(5, 0)]),
            file_signal: &|_| Default::default(),
            file_changed_since_refresh: &|_| false,
            file_unresolved_comments: &|_| 2,
            file_ci_annotations: &|_| 1,
            focused: true,
            has_conversation: true,
            category_view: false,
            selected_panel: PrPanelView::None,
            selected_file_index: 0,
            focused_dir: None,
            show_dir_headers: true,
            has_whitespace_hunks: Arc::new(vec![false]),
            search_line: None,
            show_viewed: false,
            sort_label: "path↑".to_string(),
            view_label: "flat",
            scroll: 0,
        };
        let mut terminal = Terminal::new(TestBackend::new(60, 6)).unwrap();
        terminal
            .draw(|frame| {
                render_file_list(frame, &view, frame.area());
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let conv_row: String = (0..60)
            .map(|x| buf.cell((x, 1)).unwrap().symbol())
            .collect();
        assert!(conv_row.contains("◉ Overview"), "{conv_row}");
        let row: String = (0..60)
            .map(|x| buf.cell((x, 3)).unwrap().symbol())
            .collect();
        assert!(row.contains("main.rs"), "{row}");
        assert!(row.contains(" A "), "{row}");
        assert!(row.contains("●2"), "{row}");
        assert!(row.contains("✗1"), "{row}");
        assert_eq!(
            buf.cell((2, 3)).unwrap().bg,
            crate::ui::theme::selected_row_bg()
        );

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let mut viewed_files = vec![DiffFile::from_status("main.rs", "added")];
            viewed_files[0].viewed = true;
            let nerd_view = FileListView {
                files: &viewed_files,
                ..view
            };
            let mut nerd_term = Terminal::new(TestBackend::new(60, 6)).unwrap();
            nerd_term
                .draw(|frame| {
                    render_file_list(frame, &nerd_view, frame.area());
                })
                .unwrap();
            let nerd_buf = nerd_term.backend().buffer();
            let title_row: String = (0..60)
                .map(|x| nerd_buf.cell((x, 0)).unwrap().symbol())
                .collect();
            let nerd_conv: String = (0..60)
                .map(|x| nerd_buf.cell((x, 1)).unwrap().symbol())
                .collect();
            let nerd_file: String = (0..60)
                .map(|x| nerd_buf.cell((x, 3)).unwrap().symbol())
                .collect();
            assert!(title_row.contains("\u{eab2}"), "{title_row}");
            assert!(nerd_conv.contains("\u{eac7} Overview"), "{nerd_conv}");
            assert!(nerd_file.contains("\u{ec0a}2"), "{nerd_file}");
            assert!(nerd_file.contains("\u{ea76}1"), "{nerd_file}");

            let grouped_files = vec![
                DiffFile::from_status("crates/rui-tui/src/a/one.rs", "modified"),
                DiffFile::from_status("crates/rui-tui/src/b/two.rs", "modified"),
            ];
            let group_view = FileListView {
                files: &grouped_files,
                layout: Rc::new(vec![
                    FileListLayoutItem::Directory {
                        path: "crates/rui-tui/src/a".to_string(),
                        collapsed: false,
                        category: None,
                    },
                    FileListLayoutItem::File(0),
                    FileListLayoutItem::Directory {
                        path: "crates/rui-tui/src/b".to_string(),
                        collapsed: false,
                        category: None,
                    },
                    FileListLayoutItem::File(1),
                ]),
                effective_counts: Arc::new(vec![(1, 0); 2]),
                whitespace_counts: Arc::new(vec![(0, 0); 2]),
                has_whitespace_hunks: Arc::new(vec![false; 2]),
                ..nerd_view
            };
            let mut group_term = Terminal::new(TestBackend::new(60, 10)).unwrap();
            group_term
                .draw(|frame| {
                    render_file_list(frame, &group_view, frame.area());
                })
                .unwrap();
            let group_rendered: String = group_term
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(
                group_rendered.contains("\u{ea83} crates/rui-tui/src"),
                "{group_rendered}"
            );
        });
    }

    #[test]
    fn file_list_renders_from_values_and_returns_scroll() {
        use super::{FileListLayoutItem, FileListView, render_file_list};
        use ratatui::{Terminal, backend::TestBackend};
        use std::rc::Rc;
        use std::sync::Arc;

        let files = vec![
            DiffFile::from_status("src/first.rs", "modified"),
            DiffFile::from_status("src/second.rs", "modified"),
        ];
        let view = FileListView {
            files: &files,
            layout: Rc::new(vec![
                FileListLayoutItem::File(0),
                FileListLayoutItem::File(1),
            ]),
            categories: Rc::new(Vec::new()),
            effective_counts: Arc::new(vec![(0, 0); 2]),
            whitespace_counts: Arc::new(vec![(0, 0); 2]),
            file_signal: &|_| Default::default(),
            file_changed_since_refresh: &|_| false,
            file_unresolved_comments: &|_| 0,
            file_ci_annotations: &|_| 0,
            focused: true,
            has_conversation: false,
            category_view: false,
            selected_panel: PrPanelView::None,
            selected_file_index: 1,
            focused_dir: None,
            show_dir_headers: false,
            has_whitespace_hunks: Arc::new(vec![false; 2]),
            search_line: None,
            show_viewed: false,
            sort_label: "path↑".to_string(),
            view_label: "flat",
            scroll: 0,
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 3)).unwrap();
        let mut scroll = 0;
        terminal
            .draw(|frame| scroll = render_file_list(frame, &view, frame.area()))
            .unwrap();
        let row = (0..80)
            .map(|x| terminal.backend().buffer().cell((x, 1)).unwrap().symbol())
            .collect::<String>();

        assert_eq!(scroll, 1);
        assert!(row.contains("second.rs"), "{row}");
    }

    #[test]
    fn file_list_title_omits_default_filter_chips_and_keeps_clean_count() {
        use ratatui::{Terminal, backend::TestBackend};

        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let rendered = (0..80)
            .map(|x| terminal.backend().buffer().cell((x, 0)).unwrap().symbol())
            .collect::<String>();
        assert!(rendered.contains("Files 0/0 │ sort: deps↑"), "{rendered}");
        assert!(!rendered.contains("Generated"), "{rendered}");
        assert!(!rendered.contains("No gen"), "{rendered}");
        assert!(!rendered.contains("Viewed"), "{rendered}");
    }

    #[test]
    fn category_file_list_renders_implementation_tests_github_and_other_headers() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_status("src/main.rs", "modified"),
            DiffFile::from_status("tests/main_test.rs", "modified"),
            DiffFile::from_status(".github/workflows/ci.yml", "modified"),
            DiffFile::from_status("README.md", "modified"),
        ]);
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let rendered = (0..16)
            .map(|y| {
                (0..80)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        let rendered = rendered.join("\n");

        let implementation = rendered.find("Implementation +0 -0 ─").unwrap();
        let tests = rendered.find("Tests +0 -0 ─").unwrap();
        let github = rendered.find("GitHub +0 -0 ─").unwrap();
        let other = rendered.find("Other +0 -0 ─").unwrap();
        assert!(!rendered.contains("◦ Implementation"));
        assert!(!rendered.contains("┏━"));
        assert!(implementation < tests && tests < github && github < other);
    }

    #[test]
    fn category_headers_show_the_summed_counts_of_their_files() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch = |added: usize, removed: usize| {
            let mut body = format!("@@ -1,{removed} +1,{added} @@\n");
            body.push_str(&"-old\n".repeat(removed));
            body.push_str(&"+new\n".repeat(added));
            body
        };
        app.set_diff_files_for_test(vec![
            DiffFile::from_patch("src/a.rs", &patch(2, 1), "modified"),
            DiffFile::from_patch("lib/b.rs", &patch(3, 0), "modified"),
            DiffFile::from_patch("tests/a_test.rs", &patch(7, 4), "modified"),
            DiffFile::from_status(".github/workflows/ci.yml", "modified"),
            DiffFile::from_patch("README.md", &patch(1, 1), "modified"),
        ]);
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let rendered = (0..20)
            .map(|y| {
                (0..80)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains("Implementation +5 -1 ─"), "{rendered}");
        assert!(rendered.contains("Tests +7 -4 ─"), "{rendered}");
        assert!(rendered.contains("GitHub +0 -0 ─"), "{rendered}");
        assert!(rendered.contains("Other +1 -1 ─"), "{rendered}");
    }

    #[test]
    fn category_header_keeps_zero_counts_for_a_test_heavy_pr() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_status("src/main.rs", "modified"),
            DiffFile::from_patch(
                "tests/main_test.rs",
                "@@ -1,1 +1,3 @@\n context\n+a\n+b\n",
                "modified",
            ),
        ]);
        let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let rendered = (0..8)
            .map(|y| {
                (0..60)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(rendered.contains("Implementation +0 -0 ─"), "{rendered}");
        assert!(rendered.contains("Tests +2 -0 ─"), "{rendered}");
    }

    #[test]
    fn language_headers_do_not_add_file_row_indentation() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![DiffFile::from_status("src/main.rs", "modified")]);
        let mut terminal = Terminal::new(TestBackend::new(24, 8)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let file_row = (0..8)
            .map(|y| {
                (0..24)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .find(|line| line.contains("main.rs"))
            .unwrap();

        assert!(file_row.starts_with("│    ▶ main.rs"), "{file_row:?}");
    }

    #[test]
    fn category_file_list_keeps_directory_headers_inside_each_category() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_status("app/main.rs", "modified"),
            DiffFile::from_status("app/lib.rs", "modified"),
            DiffFile::from_status("app/main_test.rs", "modified"),
            DiffFile::from_status("docs/review.md", "modified"),
        ]);
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let rendered = (0..16)
            .map(|y| {
                (0..80)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        let implementation = rendered.find("Implementation").unwrap();
        let app_dirs: Vec<_> = rendered
            .match_indices("▾ app/")
            .map(|(index, _)| index)
            .collect();
        let tests = rendered.find("Tests").unwrap();
        let other = rendered.find("Other").unwrap();
        let docs_dir = rendered.find("▾ docs/").unwrap();
        assert_eq!(app_dirs.len(), 2);
        assert!(implementation < app_dirs[0]);
        assert!(app_dirs[0] < tests && tests < app_dirs[1]);
        assert!(app_dirs[1] < other && other < docs_dir);
    }

    #[test]
    fn category_file_list_scopes_directory_stats_to_each_category() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_patch(
                "app/main.rs",
                "@@ -1,1 +1,3 @@\n-old\n+new\n+extra",
                "modified",
            ),
            DiffFile::from_patch(
                "app/main_test.rs",
                "@@ -1,1 +1,2 @@\n-old\n+test",
                "modified",
            ),
        ]);
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let rendered = (0..12)
            .map(|y| {
                (0..80)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let app_dirs: Vec<_> = rendered
            .lines()
            .filter(|line| line.contains("▾ app/"))
            .collect();

        assert_eq!(app_dirs.len(), 2);
        assert!(app_dirs.iter().any(|line| line.contains("+2 -1")));
        assert!(app_dirs.iter().any(|line| line.contains("+1 -1")));
    }

    #[test]
    fn narrow_file_list_keeps_compact_count_and_progress_bar() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut f1 = DiffFile::from_status("src/a.rs", "modified");
        f1.viewed = true;
        let f2 = DiffFile::from_status("src/b.rs", "modified");
        app.set_diff_files_for_test(vec![f1, f2]);
        let mut terminal = Terminal::new(TestBackend::new(28, 10)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let rendered = (0..28)
            .map(|x| terminal.backend().buffer().cell((x, 0)).unwrap().symbol())
            .collect::<String>();
        assert!(rendered.contains("1/2 ━━──"), "{rendered}");
    }

    #[test]
    fn narrow_file_list_does_not_leave_a_partial_sort_field() {
        use ratatui::{Terminal, backend::TestBackend};

        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut terminal = Terminal::new(TestBackend::new(16, 10)).unwrap();
        terminal
            .draw(|frame| draw_file_list(frame, &app, frame.area()))
            .unwrap();

        let rendered = (0..16)
            .map(|x| terminal.backend().buffer().cell((x, 0)).unwrap().symbol())
            .collect::<String>();
        assert!(rendered.contains("0/0"), "{rendered}");
        assert!(
            !rendered.contains("sort:"),
            "title was clipped: {rendered:?}"
        );
    }

    #[test]
    fn file_list_title_keeps_filter_fields_and_drops_sort_as_a_unit() {
        use ratatui::text::Span;

        let mut spans = vec![Span::raw("Files [0/7]")];
        spans.extend(crate::ui::title_filter_chip(
            "Generated",
            crate::ui::theme::yellow(),
        ));
        spans.extend(crate::ui::title_filter_chip(
            "Viewed",
            crate::ui::theme::yellow(),
        ));
        spans.extend(crate::ui::title_field(
            "sort",
            [("deps↑".to_string(), crate::ui::theme::dark_gray())],
        ));

        let fitted = fit_file_list_title_spans(spans, 47);
        let rendered = fitted
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();

        assert_eq!(rendered, "Files [0/7] │  Generated  │  Viewed ");
    }

    #[test]
    fn file_list_header_does_not_panic_from_zero_through_popup_width() {
        use ratatui::{Terminal, backend::TestBackend};

        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });

        for width in 0..32 {
            let mut terminal = Terminal::new(TestBackend::new(width, 10)).unwrap();
            let result = terminal.draw(|frame| draw_file_list(frame, &app, frame.area()));
            assert!(result.is_ok(), "width {width} failed: {result:?}");
        }
    }

    #[test]
    fn mechanical_hint_yields_to_whitespace_only_and_replaces_mixed_whitespace() {
        assert_eq!(file_hint_label(None, Some("moved")), Some("moved"));
        assert_eq!(
            file_hint_label(Some("mixed-ws"), Some("renamed")),
            Some("renamed")
        );
        assert_eq!(file_hint_label(Some("ws"), Some("moved")), Some("ws"));
        assert_eq!(file_hint_label(Some("mixed-ws"), None), Some("mixed-ws"));
        assert_eq!(file_hint_label(None, None), None);
    }

    #[test]
    fn file_review_hint_label_marks_whitespace_only_file() {
        let patch = "@@ -1,1 +1,1 @@\n-    let value = 1;\n+let value = 1;";
        let file = DiffFile::from_patch("src/lib.rs", patch, "modified");

        assert_eq!(file_review_hint_label(&file, (0, 0), true), Some("ws"));
    }

    #[test]
    fn file_review_hint_label_marks_mixed_whitespace_file() {
        let patch = "@@ -1,1 +1,1 @@\n-    let value = 1;\n+let value = 1;\n@@ -5,1 +5,1 @@\n-let count = 1;\n+let count = 2;";
        let file = DiffFile::from_patch("src/lib.rs", patch, "modified");

        assert_eq!(
            file_review_hint_label(&file, (1, 1), true),
            Some("mixed-ws")
        );
    }

    #[test]
    fn file_review_hint_label_does_not_mark_low_signal_file() {
        let patch = "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import";
        let file = DiffFile::from_patch("src/lib.rs", patch, "modified");

        assert_eq!(file_review_hint_label(&file, (2, 2), false), None);
    }

    #[test]
    fn file_list_file_style_keeps_low_signal_dim_when_selected() {
        use ratatui::style::Modifier;

        let file = DiffFile::from_status("src/lib.rs", "modified");

        assert_eq!(
            file_list_file_style(&file, false, true).fg,
            Some(crate::ui::theme::dark_gray())
        );
        assert_eq!(
            file_list_file_style(&file, false, false).fg,
            Some(crate::ui::theme::gray())
        );
        let selected_regular = file_list_file_style(&file, true, false);
        assert_eq!(selected_regular.fg, Some(crate::ui::theme::yellow()));
        assert!(selected_regular.add_modifier.contains(Modifier::BOLD));
        let selected_low_signal = file_list_file_style(&file, true, true);
        assert_eq!(selected_low_signal.fg, Some(crate::ui::theme::dark_gray()));
        assert!(selected_low_signal.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn file_list_low_signal_excludes_generated_files() {
        let patch = "@@ -1,1 +1,1 @@\n-use old::Thing;\n+use new::Thing;";
        let mut generated = DiffFile::from_patch("src/generated.rs", patch, "modified");
        generated.generated = true;
        let normal = DiffFile::from_patch("src/imports.rs", patch, "modified");
        let low_signal = |file: &DiffFile| {
            crate::pipeline::density::file_signal(
                file,
                0,
                &crate::moved::MovedCodeMap::empty(),
                &Default::default(),
                false,
            )
            .is_low_signal()
        };

        assert!(!low_signal(&generated));
        assert!(low_signal(&normal));
    }

    #[test]
    fn file_list_whitespace_counts_filter_changes_before_marking_low_signal() {
        let low_signal_patch =
            "@@ -1,1 +1,2 @@\n-    use old::Thing;\n+use old::Thing;\n+// explain the import";
        let real_patch = "@@ -1,1 +1,1 @@\n-let value = 1;\n+let value = 2;";
        let low_signal = DiffFile::from_patch("src/imports.rs", low_signal_patch, "modified");
        let real = DiffFile::from_patch("src/value.rs", real_patch, "modified");
        let files = [low_signal, real];

        let counts = file_list_counts(&files, true);
        let low_signal_files: Vec<bool> = files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                crate::pipeline::density::file_signal(
                    file,
                    index,
                    &crate::moved::MovedCodeMap::empty(),
                    &Default::default(),
                    true,
                )
                .is_low_signal()
            })
            .collect();

        assert_eq!(counts, vec![(1, 0), (1, 1)]);
        assert_eq!(low_signal_files, vec![true, false]);
        assert_eq!(
            file_review_hint_label(
                &DiffFile::from_patch(
                    "src/imports.rs",
                    "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
                    "modified",
                ),
                (2, 2),
                false,
            ),
            None
        );
    }

    #[test]
    fn whitespace_only_file_count_ignores_real_changes() {
        let whitespace_patch = "@@ -1,1 +1,1 @@\n-    let value = 1;\n+let value = 1;";
        let real_patch = "@@ -1,1 +1,1 @@\n-let value = 1;\n+let value = 2;";
        let files = vec![
            DiffFile::from_patch("src/ws.rs", whitespace_patch, "modified"),
            DiffFile::from_patch("src/real.rs", real_patch, "modified"),
        ];

        assert_eq!(
            whitespace_only_file_count(&files, &[(0, 0), (1, 1)], &[true, false]),
            1
        );
    }

    #[test]
    fn shared_dir_prefix_segments_omits_common_leading_dirs() {
        let prefix = shared_dir_prefix_segments(["src/app", "src/ui", "src/types"]);
        assert_eq!(prefix, 1);
        assert_eq!(abbreviated_dir_label("src/app", prefix), "app/");
        assert_eq!(abbreviated_dir_label("src/types", prefix), "types/");
    }

    #[test]
    fn shared_dir_prefix_segments_keeps_prefix_when_dir_would_be_empty() {
        let prefix = shared_dir_prefix_segments(["src", "src/ui"]);
        assert_eq!(prefix, 1);
        assert_eq!(abbreviated_dir_label("src", prefix), ".");
        assert_eq!(abbreviated_dir_label("src/ui", prefix), "ui/");
    }

    #[test]
    fn displayed_dir_prefix_segments_ignores_hidden_non_matching_dirs() {
        let prefix =
            displayed_dir_prefix_segments(["server/api", "server/domain"], ["server/grpc"]);
        assert_eq!(prefix, 1);
    }

    #[test]
    fn displayed_dir_group_segments_prefers_deeper_common_prefixes() {
        let groups = displayed_dir_group_segments(
            [
                "packages/backend/api",
                "packages/backend/worker",
                "packages/frontend/admin/src",
                "packages/frontend/buyer/src",
            ],
            std::iter::empty(),
        );

        assert_eq!(groups.get("packages/backend/api"), Some(&2));
        assert_eq!(groups.get("packages/backend/worker"), Some(&2));
        assert_eq!(groups.get("packages/frontend/admin/src"), Some(&2));
        assert_eq!(groups.get("packages/frontend/buyer/src"), Some(&2));
    }

    #[test]
    fn displayed_dir_group_segments_stays_single_level_with_nested_dirs() {
        let groups = displayed_dir_group_segments(
            [
                "server/component/order-service/internal/domain/graphql/catalog",
                "server/component/order-service/internal/usecase",
                "server/component/billing-service/graphql/catalog",
                "server/component/billing-service/internal/domain/invoice",
                "server/component/billing-service/internal/domain/payment",
                "server/component/billing-service/internal/handler/grpc",
            ],
            std::iter::empty(),
        );

        assert_eq!(
            groups.get("server/component/billing-service/internal/domain/invoice"),
            Some(&3)
        );
        assert_eq!(
            groups.get("server/component/order-service/internal/domain/graphql/catalog"),
            Some(&3)
        );
    }

    #[test]
    fn displayed_dir_group_segments_counts_collapsed_dirs() {
        let groups = displayed_dir_group_segments(
            ["packages/frontend/admin/src"],
            ["packages/frontend/buyer/src"],
        );

        assert_eq!(groups.get("packages/frontend/admin/src"), Some(&2));
    }

    #[test]
    fn displayed_dir_group_segments_keeps_server_groups_with_single_generated_tree() {
        let groups = displayed_dir_group_segments(
            [
                "lib/generated/component/billing-service/catalog",
                "server/component/order-service/internal/domain/graphql/catalog",
                "server/component/order-service/internal/usecase",
                "server/component/billing-service/graphql/catalog",
                "server/component/billing-service/internal/domain/invoice",
            ],
            std::iter::empty(),
        );

        assert_eq!(
            groups.get("lib/generated/component/billing-service/catalog"),
            Some(&1)
        );
        assert_eq!(
            groups.get("server/component/billing-service/internal/domain/invoice"),
            Some(&3)
        );
    }
}
