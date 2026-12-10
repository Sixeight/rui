use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, HelpCategory, KeymapContext, help_entry_matches, help_query_tokens};
use crate::ui::{
    list,
    popup::{self, PopupAccent, help_popup_size, popup_help, render_popup_shell_with_area},
    theme, wrap_to_width,
};

struct LegendItem {
    symbol: &'static str,
    desc: &'static str,
    keywords: &'static str,
    color: Option<Color>,
}

const SYMBOL_LEGEND: &[LegendItem] = &[
    LegendItem {
        symbol: "✓ / ✗ / ○ / ‖ / ·",
        desc: "CI passed / failed / running / pending / no checks",
        keywords: "checks status build",
        color: None,
    },
    LegendItem {
        symbol: "⚙ / ?",
        desc: "Agent working (yellow) / needs input (red ?) / done (green)",
        keywords: "claude background blocked",
        color: None,
    },
    LegendItem {
        symbol: "● / ◉ / ◌",
        desc: "Open / auto-merge / draft PR",
        keywords: "state open auto-merge draft",
        color: None,
    },
    LegendItem {
        symbol: "⊘   ⚠",
        desc: "Muted PR, merge conflict",
        keywords: "mute conflicting warning",
        color: None,
    },
    LegendItem {
        symbol: "┌ / ├ / └ / ┆",
        desc: "Stacked PR (base / branch / leaf / partial)",
        keywords: "stack tree hierarchy",
        color: None,
    },
    LegendItem {
        symbol: "green / magenta",
        desc: "Ready to merge / auto-merge enabled",
        keywords: "color status",
        color: None,
    },
    LegendItem {
        symbol: "gray / bold",
        desc: "Draft PR / review directly requested",
        keywords: "color requested",
        color: None,
    },
    LegendItem {
        symbol: "#1234",
        desc: "My PR (highlighted number)",
        keywords: "mine author number highlight",
        color: None,
    },
];

pub fn draw_help(frame: &mut Frame, app: &App) {
    let area = app.content_area(frame.area());
    let (popup_w, popup_h) = help_popup_size(area);

    let query = app.help_query();
    let searching = app.help_search_editing();
    let categories = app.available_help_categories();
    let tab_count = 1 + categories.len();
    let active_tab = app.help_tab().min(tab_count.saturating_sub(1));
    let selected_category = active_tab
        .checked_sub(1)
        .and_then(|idx| categories.get(idx).copied());

    let inner_w = popup_w.saturating_sub(4) as usize;
    let body = build_help_body(
        app,
        &categories,
        selected_category,
        query,
        app.help_selected(),
        inner_w,
    );

    let content_h = popup_h.saturating_sub(2).saturating_sub(3) as usize;
    let max_scroll = body.lines.len().saturating_sub(content_h);
    let mut scroll = app.help_scroll().min(max_scroll);
    if app.help_follow_selection()
        && content_h > 0
        && let Some((sel_start, sel_end)) = body.selected_lines
    {
        if sel_start < scroll {
            scroll = sel_start;
        } else if sel_end > scroll + content_h {
            scroll = sel_end.saturating_sub(content_h).min(max_scroll);
        }
    }
    app.set_help_scroll(scroll);
    app.set_help_viewport(content_h);
    app.set_help_max_scroll(max_scroll);

    let title = match app.keymap_context() {
        KeymapContext::List => " Help: PR List ",
        KeymapContext::AgentList => " Help: Agents ",
        KeymapContext::ReviewFileList => " Help: File List ",
        KeymapContext::ReviewDiffContent => " Help: Diff ",
    };
    let bottom_hint = help_footer_line(
        popup_w,
        searching,
        !query.is_empty(),
        body.selected_lines.is_some(),
        scroll,
        content_h,
        body.lines.len(),
    );

    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        popup_w,
        popup_h,
        title,
        &bottom_hint,
        PopupAccent::Info,
    );
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(inner);

    frame.render_widget(
        Paragraph::new(search_bar_line(
            query,
            searching,
            body.matched_count,
            inner.width as usize,
        )),
        chunks[0],
    );

    let tab_line = if !query.is_empty() {
        Line::from(Span::styled(
            "  Searching all categories — Esc to clear",
            theme::muted(),
        ))
    } else {
        category_tab_line(&categories, active_tab, inner.width as usize)
    };
    frame.render_widget(Paragraph::new(tab_line), chunks[1]);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(inner.width as usize),
            Style::default().fg(theme::separator_color()),
        ))),
        chunks[2],
    );

    let visible_height = chunks[3].height as usize;
    let max_scroll = body.lines.len().saturating_sub(visible_height);
    let mut scroll = app.help_scroll().min(max_scroll);
    if app.help_follow_selection()
        && visible_height > 0
        && let Some((sel_start, sel_end)) = body.selected_lines
    {
        if sel_start < scroll {
            scroll = sel_start;
        } else if sel_end > scroll + visible_height {
            scroll = sel_end.saturating_sub(visible_height).min(max_scroll);
        }
    }
    app.set_help_scroll(scroll);
    app.set_help_viewport(visible_height);
    app.set_help_max_scroll(max_scroll);

    let total_lines = body.lines.len();
    let visible: Vec<Line<'static>> = body
        .lines
        .into_iter()
        .skip(scroll)
        .take(visible_height)
        .collect();
    frame.render_widget(Paragraph::new(visible), chunks[3]);
    super::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        total_lines,
        visible_height,
        scroll,
        true,
    );
}

struct HelpBody {
    lines: Vec<Line<'static>>,
    matched_count: usize,
    selected_lines: Option<(usize, usize)>,
}

fn build_help_body(
    app: &App,
    categories: &[HelpCategory],
    selected_category: Option<HelpCategory>,
    query: &str,
    selected_command: usize,
    width: usize,
) -> HelpBody {
    let context = app.keymap_context();
    let entries = app.available_help_entries();
    let key_col = key_column_width(width);
    let tokens = help_query_tokens(query);
    let filtering = !tokens.is_empty();

    let mut lines = Vec::new();
    let mut matched_count = 0;

    if !filtering && selected_category.is_none() {
        if let Some(prefix) = app.pending_prefix() {
            let prefix_hints = app.available_prefix_hints(prefix);
            if !prefix_hints.is_empty() {
                let prefix_key = crate::app::prefix_key(prefix);
                let title = format!(
                    "[{prefix_key}] {} (active)",
                    crate::app::prefix_label(prefix)
                );
                lines.push(section_header(&title));
                for hint in prefix_hints {
                    let full_key = format!("{prefix_key}{}", hint.keys);
                    lines.extend(render_entry_lines(
                        &full_key, hint.desc, key_col, width, false,
                    ));
                }
                lines.push(Line::raw(""));
            }
        } else {
            let summary_lines = render_prefix_summary(app, width);
            if !summary_lines.is_empty() {
                lines.extend(summary_lines);
                lines.push(Line::raw(""));
            }
        }
    }

    let visible_categories: Vec<HelpCategory> = if filtering {
        categories.to_vec()
    } else if let Some(category) = selected_category {
        vec![category]
    } else {
        categories.to_vec()
    };

    let mut runnable_total = 0usize;
    for category in &visible_categories {
        if *category == HelpCategory::Symbols {
            continue;
        }
        let section_title = category.section_title(context);
        let tab_label = category.tab_label();
        for entry in &entries {
            if entry.category == *category
                && entry.command.is_some()
                && (!filtering || help_entry_matches(entry, section_title, tab_label, &tokens))
            {
                runnable_total += 1;
            }
        }
    }
    let clamped_selected = runnable_total
        .checked_sub(1)
        .map(|last| selected_command.min(last));
    let mut runnable_idx = 0usize;
    let mut selected_lines = None;

    for category in visible_categories {
        if category == HelpCategory::Symbols {
            let (symbol_lines, count) = render_symbol_sections(&tokens, key_col, width);
            if count > 0 {
                if !lines.is_empty() {
                    lines.push(Line::raw(""));
                }
                lines.extend(symbol_lines);
                matched_count += count;
            }
            continue;
        }

        let section_title = category.section_title(context);
        let tab_label = category.tab_label();
        let mut section_entries = Vec::new();
        for entry in &entries {
            if entry.category != category {
                continue;
            }
            if !filtering || help_entry_matches(entry, section_title, tab_label, &tokens) {
                section_entries.push(*entry);
            }
        }

        if section_entries.is_empty() {
            continue;
        }

        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        lines.push(section_header(section_title));
        for entry in section_entries {
            matched_count += 1;
            let is_selected = if entry.command.is_some() {
                let selected = clamped_selected == Some(runnable_idx);
                runnable_idx += 1;
                selected
            } else {
                false
            };
            let start = lines.len();
            lines.extend(render_entry_lines(
                entry.keys,
                entry.desc,
                key_col,
                width,
                is_selected,
            ));
            if is_selected {
                selected_lines = Some((start, lines.len()));
            }
        }
    }

    if filtering && matched_count == 0 {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("  No shortcuts matching \"{query}\"."),
            Style::default().fg(theme::yellow()),
        )));
        lines.push(Line::from(Span::styled(
            "  Try a broader goal word (e.g. copy, filter, split, review, agent) or press Esc to clear.",
            theme::muted(),
        )));
    }

    HelpBody {
        lines,
        matched_count,
        selected_lines,
    }
}

fn matches_tokens(haystack: &str, tokens: &[String]) -> bool {
    let lower = haystack.to_lowercase();
    tokens.iter().all(|token| lower.contains(token.as_str()))
}

fn render_symbol_sections(
    tokens: &[String],
    key_col: usize,
    width: usize,
) -> (Vec<Line<'static>>, usize) {
    let filtering = !tokens.is_empty();
    let mut lines = Vec::new();
    let mut count = 0;

    let mut matched_symbols = Vec::new();
    for (idx, item) in SYMBOL_LEGEND.iter().enumerate() {
        let symbol = match idx {
            0 => crate::ui::icons::ci_legend_symbols(),
            1 => crate::ui::icons::agent_legend_symbols(),
            2 => crate::ui::icons::pr_state_legend_symbols(),
            3 => crate::ui::icons::muted_conflict_legend_symbols(),
            _ => item.symbol,
        };
        let haystack = format!("symbols legend {} {} {}", symbol, item.desc, item.keywords);
        if !filtering || matches_tokens(&haystack, tokens) {
            let style = (idx == 7).then(|| Style::default().fg(theme::cyan()));
            matched_symbols.push((symbol, style, item.desc));
        }
    }

    if !matched_symbols.is_empty() {
        lines.push(section_header("Symbols"));
        for (symbol, style, desc) in matched_symbols {
            count += 1;
            match style {
                Some(key_style) => lines.extend(render_styled_entry_lines(
                    symbol, key_style, desc, key_col, width, false,
                )),
                None => lines.extend(render_entry_lines(symbol, desc, key_col, width, false)),
            }
        }
    }

    let mut matched_commits = Vec::new();
    for kind in list::COMMIT_TYPES {
        let color = list::commit_type_color(kind);
        let desc = commit_type_description(kind);
        let haystack = format!("commit types conventional {kind} {desc}");
        if !filtering || matches_tokens(&haystack, tokens) {
            matched_commits.push((kind, color, desc));
        }
    }
    let extra_commit_items = [LegendItem {
        symbol: "type!",
        desc: "Breaking change (e.g. feat!:)",
        keywords: "commit types conventional major red bold",
        color: Some(theme::red()),
    }];
    let matched_extra: Vec<&LegendItem> = extra_commit_items
        .iter()
        .filter(|item| {
            !filtering
                || matches_tokens(
                    &format!("{} {} {}", item.symbol, item.desc, item.keywords),
                    tokens,
                )
        })
        .collect();

    if !matched_commits.is_empty() || !matched_extra.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        lines.push(section_header("Commit types"));
        for (kind, color, desc) in matched_commits {
            count += 1;
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {kind:<width$}", width = key_col),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(desc.to_string(), Style::default().fg(theme::white())),
            ]));
        }
        for item in matched_extra {
            count += 1;
            let key_style = Style::default()
                .fg(item.color.unwrap_or(theme::yellow()))
                .add_modifier(Modifier::BOLD);
            lines.extend(render_styled_entry_lines(
                item.symbol,
                key_style,
                item.desc,
                key_col,
                width,
                false,
            ));
        }
    }

    (lines, count)
}

fn commit_type_description(kind: &str) -> &'static str {
    match kind {
        "feat" => "New feature",
        "fix" => "Bug fix",
        "refactor" => "Code refactoring",
        "perf" => "Performance improvement",
        "test" => "Tests",
        "docs" => "Documentation",
        "ci" => "CI configuration",
        "build" => "Build system or dependencies",
        "style" => "Formatting or style",
        "chore" => "Maintenance / chore",
        "revert" => "Revert previous change",
        _ => "Commit type",
    }
}

fn key_column_width(inner_width: usize) -> usize {
    if inner_width < 46 {
        12
    } else if inner_width < 58 {
        14
    } else {
        17
    }
}

fn render_prefix_summary(app: &App, width: usize) -> Vec<Line<'static>> {
    let prefixes = app.available_prefixes();
    if prefixes.is_empty() {
        return Vec::new();
    }

    let key_style = Style::default()
        .fg(theme::yellow())
        .add_modifier(Modifier::BOLD);
    let label_style = Style::default().fg(theme::white());
    let sep = "  ·  ";
    let sep_w = sep.width();

    let mut lines = vec![section_header("Prefixes")];
    let mut cur_spans = vec![Span::raw("  ")];
    let mut cur_w = 2usize;
    let mut first = true;

    for prefix in prefixes {
        let key = crate::app::prefix_key(prefix);
        let label = crate::app::prefix_label(prefix);
        let item_w = key.width() + 1 + label.width();
        let needed = if first { item_w } else { sep_w + item_w };
        if !first && cur_w + needed > width {
            lines.push(Line::from(cur_spans));
            cur_spans = vec![Span::raw("  ")];
            cur_w = 2;
            first = true;
        }
        if !first {
            cur_spans.push(Span::styled(sep, theme::muted()));
            cur_w += sep_w;
        }
        cur_spans.push(Span::styled(key.to_string(), key_style));
        cur_spans.push(Span::styled(format!(" {label}"), label_style));
        cur_w += item_w;
        first = false;
    }
    lines.push(Line::from(cur_spans));
    lines
}

fn section_header(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("  ── {title} ──"),
        Style::default()
            .fg(theme::cyan())
            .add_modifier(Modifier::BOLD),
    ))
}

fn render_entry_lines(
    keys: &str,
    desc: &str,
    key_col: usize,
    inner_width: usize,
    selected: bool,
) -> Vec<Line<'static>> {
    let key_style = Style::default()
        .fg(theme::yellow())
        .add_modifier(Modifier::BOLD);
    render_styled_entry_lines(keys, key_style, desc, key_col, inner_width, selected)
}

fn render_styled_entry_lines(
    keys: &str,
    key_style: Style,
    desc: &str,
    key_col: usize,
    inner_width: usize,
    selected: bool,
) -> Vec<Line<'static>> {
    let row_bg = selected.then_some(theme::selected_row_bg());
    let with_bg = |style: Style| match row_bg {
        Some(bg) => style.bg(bg),
        None => style,
    };
    let key_style = with_bg(key_style);
    let desc_style = with_bg(Style::default().fg(theme::white()));
    let plain_style = with_bg(Style::default());
    let marker = if selected {
        Span::styled(
            super::icons::selection_marker(),
            with_bg(
                Style::default()
                    .fg(theme::cyan())
                    .add_modifier(Modifier::BOLD),
            ),
        )
    } else {
        Span::styled(theme::SELECTION_MARKER_BLANK, plain_style)
    };

    let key_w = keys.width();
    let pad = key_col.saturating_sub(key_w);
    let prefix_w = 2 + key_w + pad + 2;
    let run_badge = " ↵ run ";
    let badge_w = if selected { run_badge.width() } else { 0 };
    let desc_budget = inner_width.saturating_sub(prefix_w + badge_w);

    if desc_budget == 0 || desc.width() <= desc_budget {
        let mut spans = vec![
            marker,
            Span::styled(keys.to_string(), key_style),
            Span::styled(" ".repeat(pad), plain_style),
            Span::styled("  ", plain_style),
            Span::styled(desc.to_string(), desc_style),
        ];
        if selected {
            let used = prefix_w + desc.width();
            if used + badge_w <= inner_width {
                let gap = inner_width.saturating_sub(used + badge_w);
                spans.push(Span::styled(" ".repeat(gap), plain_style));
                spans.push(Span::styled(
                    run_badge,
                    with_bg(Style::default().fg(theme::cyan())),
                ));
            }
        }
        let mut line = Line::from(spans);
        if let Some(bg) = row_bg {
            line = line.style(Style::default().bg(bg));
        }
        return vec![line];
    }

    let wrapped = wrap_to_width(desc, desc_budget);
    let indent = " ".repeat(prefix_w);
    wrapped
        .into_iter()
        .enumerate()
        .map(|(index, chunk)| {
            let mut spans = if index == 0 {
                let mut s = vec![
                    marker.clone(),
                    Span::styled(keys.to_string(), key_style),
                    Span::styled(" ".repeat(pad), plain_style),
                    Span::styled("  ", plain_style),
                    Span::styled(chunk.clone(), desc_style),
                ];
                if selected {
                    let used = prefix_w + chunk.width();
                    if used + badge_w <= inner_width {
                        let gap = inner_width.saturating_sub(used + badge_w);
                        s.push(Span::styled(" ".repeat(gap), plain_style));
                        s.push(Span::styled(
                            run_badge,
                            with_bg(Style::default().fg(theme::cyan())),
                        ));
                    }
                }
                s
            } else {
                vec![
                    Span::styled(indent.clone(), plain_style),
                    Span::styled(chunk, desc_style),
                ]
            };
            if let Some(bg) = row_bg {
                let used: usize = spans.iter().map(Span::width).sum();
                if used < inner_width {
                    spans.push(Span::styled(" ".repeat(inner_width - used), plain_style));
                }
                Line::from(spans).style(Style::default().bg(bg))
            } else {
                Line::from(spans)
            }
        })
        .collect()
}

fn search_bar_line(
    query: &str,
    searching: bool,
    matched_count: usize,
    width: usize,
) -> Line<'static> {
    let count_text = if query.is_empty() {
        format!("{matched_count} keys")
    } else if matched_count == 1 {
        "1 match".to_string()
    } else {
        format!("{matched_count} matches")
    };
    let count_style = if !query.is_empty() && matched_count == 0 {
        Style::default().fg(theme::yellow())
    } else {
        theme::muted()
    };

    let mut left_spans = vec![Span::raw(" "), popup::search_prompt_span()];
    if query.is_empty() && !searching {
        left_spans.push(Span::styled(
            "search by goal or key (e.g. split, copy, blame)",
            theme::muted(),
        ));
    } else {
        left_spans.extend(popup::input_spans(
            query,
            searching.then(|| query.chars().count()),
        ));
    }

    let left_w: usize = left_spans.iter().map(Span::width).sum();
    let right_w = count_text.width() + 1;
    if left_w + right_w < width {
        let gap = width.saturating_sub(left_w + right_w);
        left_spans.push(Span::raw(" ".repeat(gap)));
        left_spans.push(Span::styled(format!("{count_text} "), count_style));
    }
    Line::from(left_spans)
}

fn category_tab_line(
    categories: &[HelpCategory],
    active_tab: usize,
    width: usize,
) -> Line<'static> {
    let mut labels: Vec<String> = Vec::with_capacity(1 + categories.len());
    labels.push("All".to_string());
    labels.extend(categories.iter().map(|cat| cat.tab_label().to_string()));

    let tab_widths: Vec<usize> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| {
            if i == active_tab {
                label.width() + 2
            } else {
                label.width()
            }
        })
        .collect();

    let total_width: usize =
        2 + tab_widths.iter().sum::<usize>() + labels.len().saturating_sub(1) * 2;

    let (start, end) = if total_width <= width {
        (0, labels.len())
    } else {
        // Keep the active tab inside the visible horizontal window.
        let budget = width.saturating_sub(6); // reserve room for `‹ ` and ` ›`
        let mut start = active_tab;
        let mut end = active_tab + 1;
        let mut used = tab_widths[active_tab];
        loop {
            let mut grew = false;
            if end < labels.len() && used + 2 + tab_widths[end] <= budget {
                used += 2 + tab_widths[end];
                end += 1;
                grew = true;
            }
            if start > 0 && used + 2 + tab_widths[start - 1] <= budget {
                start -= 1;
                used += 2 + tab_widths[start];
                grew = true;
            }
            if !grew {
                break;
            }
        }
        (start, end)
    };

    let mut spans = Vec::new();
    if start > 0 {
        spans.push(Span::styled(" ‹ ", theme::muted()));
    } else {
        spans.push(Span::raw("  "));
    }

    for (idx, label) in labels.iter().enumerate().take(end).skip(start) {
        if idx > start {
            spans.push(Span::raw("  "));
        }
        if idx == active_tab {
            spans.push(Span::styled(
                format!(" {label} "),
                popup::focused_chip_style(PopupAccent::Info),
            ));
        } else {
            spans.push(Span::styled(
                label.clone(),
                Style::default().fg(theme::gray()),
            ));
        }
    }

    if end < labels.len() {
        spans.push(Span::styled(" ›", theme::muted()));
    }

    Line::from(spans)
}

fn help_footer_line(
    popup_w: u16,
    searching: bool,
    has_query: bool,
    has_runnable: bool,
    scroll: usize,
    visible_h: usize,
    total_lines: usize,
) -> String {
    let budget = popup_w.saturating_sub(2) as usize;
    let position = (total_lines > visible_h && visible_h > 0).then(|| {
        let start = scroll + 1;
        let end = (scroll + visible_h).min(total_lines);
        format!("{start}-{end}/{total_lines}")
    });

    let candidates: Vec<Vec<(&str, &str)>> = if searching {
        if has_runnable {
            vec![
                vec![
                    ("Enter", "run"),
                    ("↑/↓", "select"),
                    ("Esc", "stop"),
                    ("Ctrl-w", "del word"),
                ],
                vec![("Enter", "run"), ("↑/↓", "select"), ("Esc", "stop")],
                vec![("Enter", "run"), ("Esc", "stop")],
            ]
        } else {
            vec![
                vec![("Esc", "stop"), ("Ctrl-w", "del word"), ("type", "filter")],
                vec![("Esc", "stop")],
            ]
        }
    } else if has_query {
        if has_runnable {
            vec![
                vec![
                    ("Enter", "run"),
                    ("j/k", "select"),
                    ("/", "edit"),
                    ("Esc", "clear"),
                    ("q/?", "close"),
                ],
                vec![("Enter", "run"), ("Esc", "clear"), ("q", "close")],
                vec![("Enter", "run"), ("q", "close")],
            ]
        } else {
            vec![
                vec![("/", "edit"), ("Esc", "clear"), ("q/?", "close")],
                vec![("Esc", "clear"), ("q", "close")],
            ]
        }
    } else if has_runnable {
        vec![
            vec![
                ("Enter", "run"),
                ("/", "search"),
                ("Tab/←→", "category"),
                ("j/k", "select"),
                ("q/Esc", "close"),
            ],
            vec![
                ("Enter", "run"),
                ("/", "search"),
                ("Tab", "category"),
                ("q", "close"),
            ],
            vec![("Enter", "run"), ("/", "search"), ("q/Esc", "close")],
        ]
    } else {
        vec![
            vec![
                ("/", "search"),
                ("Tab/←→", "category"),
                ("j/k", "scroll"),
                ("q/Esc", "close"),
            ],
            vec![("/", "search"), ("Tab", "category"), ("q/Esc", "close")],
            vec![("/", "search"), ("q/Esc", "close")],
        ]
    };

    for parts in &candidates {
        let mut with_pos = parts.clone();
        if let Some(pos) = position.as_deref() {
            with_pos.push(("", pos));
        }
        let line = format_footer(&with_pos);
        if line.width() <= budget {
            return line;
        }
    }

    let fallback = candidates.last().unwrap();
    popup_help(fallback)
}

fn format_footer(parts: &[(&str, &str)]) -> String {
    let joined = parts
        .iter()
        .map(|(key, action)| {
            if key.is_empty() {
                (*action).to_string()
            } else {
                format!("{key} {action}")
            }
        })
        .collect::<Vec<_>>()
        .join(" \u{2502} ");
    format!(" {joined} ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::PendingPrefix;
    use crate::local::LocalRepo;
    use crate::types::DiffFocus;
    use ratatui::{Terminal, backend::TestBackend};

    fn test_app() -> App {
        App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    fn body_text(app: &App, tab: Option<HelpCategory>, query: &str) -> (String, usize) {
        let categories = app.available_help_categories();
        let body = build_help_body(app, &categories, tab, query, 0, 80);
        let text = body
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (text, body.matched_count)
    }

    #[test]
    fn list_help_is_grouped_by_user_goal_with_full_chords() {
        let app = test_app();
        let (text, count) = body_text(&app, None, "");

        assert!(count > 20);
        assert!(text.contains("Navigate & Open"));
        assert!(text.contains("Search, Filter & Sort"));
        assert!(text.contains("PR & Section Actions"));
        assert!(text.contains("Copy & External Tools"));
        assert!(text.contains("Agents"));
        assert!(text.contains("App & Logs"));
        assert!(text.contains("Symbols"));
        assert!(text.contains("Commit types"));
        // Full chords appear directly rather than requiring prefix lookup.
        assert!(text.contains("fd"));
        assert!(text.contains("yu"));
        assert!(text.contains("gf"));
        assert!(text.contains("ba"));
        assert!(text.contains("Open error log"));
        assert!(text.contains("Open background task log"));
    }

    #[test]
    fn intent_search_finds_shortcuts_by_synonyms_and_multi_word_queries() {
        let mut app = test_app();
        app.set_review_screen_for_test(DiffFocus::DiffContent);

        let (split_text, split_count) = body_text(&app, None, "split");
        assert!(split_count >= 1);
        assert!(split_text.contains("p / fp"));
        assert!(split_text.contains("side-by-side"));

        let (blame_text, blame_count) = body_text(&app, None, "blame");
        assert_eq!(blame_count, 1);
        assert!(blame_text.contains("gb"));

        let (copy_url_text, copy_url_count) = body_text(&app, None, "copy url");
        assert!(copy_url_count >= 1);
        assert!(copy_url_text.contains("yu"));
        assert!(copy_url_text.contains("Copy PR URL"));

        let (browser_text, browser_count) = body_text(&app, None, "browser");
        assert_eq!(browser_count, 1);
        assert!(browser_text.contains("Open PR or links in browser"));

        let (claude_text, claude_count) = body_text(&app, None, "claude");
        assert!(claude_count >= 4);
        assert!(claude_text.contains("ba"));
        assert!(claude_text.contains("Alt-r"));
    }

    #[test]
    fn search_returns_only_matching_entries_without_unrelated_neighbors() {
        let mut app = test_app();
        app.set_review_screen_for_test(DiffFocus::DiffContent);

        let (text, count) = body_text(&app, None, "approve");
        assert_eq!(count, 1);
        assert!(text.contains("Approve PR"));
        assert!(!text.contains("Delete pending"));
        assert!(!text.contains("Discard pending review"));
    }

    #[test]
    fn search_ignores_active_category_tab_and_searches_everything() {
        let mut app = test_app();
        app.set_review_screen_for_test(DiffFocus::DiffContent);

        let (text, count) = body_text(&app, Some(HelpCategory::App), "definition");
        assert_eq!(count, 2);
        assert!(text.contains("gd"));
        assert!(text.contains("gD"));
    }

    #[test]
    fn selecting_a_single_category_tab_scopes_the_view() {
        let mut app = test_app();
        app.set_review_screen_for_test(DiffFocus::DiffContent);

        let (text, count) = body_text(&app, Some(HelpCategory::Code), "");
        assert_eq!(count, 8);
        assert!(text.contains("Code Navigation"));
        assert!(text.contains("gd"));
        assert!(text.contains("gb"));
        assert!(!text.contains("Approve PR"));
        assert!(!text.contains("Copy PR URL"));
    }

    #[test]
    fn search_in_list_matches_symbol_legend_and_commit_types() {
        let app = test_app();

        let (conflict_text, conflict_count) = body_text(&app, None, "conflict");
        assert!(conflict_count >= 1);
        assert!(conflict_text.contains("merge conflict"));

        let (feat_text, feat_count) = body_text(&app, None, "feat");
        assert!(feat_count >= 1);
        assert!(feat_text.contains("feat"));
        assert!(feat_text.contains("New feature"));

        let (breaking_text, breaking_count) = body_text(&app, None, "breaking");
        assert!(breaking_count >= 1);
        assert!(breaking_text.contains("type!"));
        assert!(breaking_text.contains("Breaking change"));

        let (stack_text, stack_count) = body_text(&app, None, "stack");
        assert!(stack_count >= 1);
        assert!(stack_text.contains("┌ / ├ / └ / ┆"));
        assert!(stack_text.contains("Stacked PR (base / branch / leaf / partial)"));

        let (mine_text, mine_count) = body_text(&app, None, "mine");
        assert!(mine_count >= 1);
        assert!(mine_text.contains("#1234"));
        assert!(mine_text.contains("My PR (highlighted number)"));

        let (draft_text, draft_count) = body_text(&app, None, "draft");
        assert!(draft_count >= 1);
        assert!(draft_text.contains("● / ◉ / ◌"));
        assert!(draft_text.contains("Open / auto-merge / draft PR"));
    }

    #[test]
    fn active_pending_prefix_appears_at_top_of_help() {
        let mut app = test_app();
        app.start_prefix(PendingPrefix::Filter);

        let (text, _) = body_text(&app, None, "");
        let first_line = text.lines().next().unwrap_or("");
        assert!(first_line.contains("[f] Filter (active)"));
        assert!(text.contains("fd"));
        assert!(text.contains("fo"));
    }

    #[test]
    fn no_match_search_shows_helpful_guidance() {
        let app = test_app();
        let (text, count) = body_text(&app, None, "zzzznotathing");

        assert_eq!(count, 0);
        assert!(text.contains("No shortcuts matching"));
        assert!(text.contains("Esc"));
    }

    #[test]
    fn draw_help_renders_cleanly_at_common_and_narrow_sizes() {
        for (w, h) in [(120, 36), (80, 24), (54, 16)] {
            let mut app = test_app();
            app.set_review_screen_for_test(DiffFocus::DiffContent);
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| draw_help(frame, &app)).unwrap();

            let rendered: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(rendered.contains("Help: Diff"), "missing title at {w}x{h}");
            assert!(rendered.contains("All"), "missing All tab at {w}x{h}");
        }
    }

    #[test]
    fn help_footer_fits_every_popup_width_and_shows_scroll_range() {
        for popup_w in [50u16, 60, 80, 100] {
            let footer = help_footer_line(popup_w, false, false, true, 0, 20, 65);
            assert!(
                footer.width() <= popup_w.saturating_sub(2) as usize,
                "footer {footer:?} overflowed popup width {popup_w}"
            );
            assert!(
                footer.contains("Enter run"),
                "footer {footer:?} omitted Enter run hint"
            );
            assert!(
                footer.contains("1-20/65"),
                "footer {footer:?} hid scroll range"
            );
        }
    }

    #[test]
    fn selected_runnable_help_entry_shows_marker_and_run_badge() {
        let mut app = test_app();
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        let categories = app.available_help_categories();
        let body = build_help_body(&app, &categories, None, "split", 0, 80);

        assert!(body.selected_lines.is_some());
        let (start, end) = body.selected_lines.unwrap();
        let selected_text: String = body.lines[start..end]
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect();
        assert!(selected_text.contains("▶ "));
        assert!(selected_text.contains("↵ run"));
        assert!(selected_text.contains("p / fp"));
    }

    #[test]
    fn all_tab_shows_available_prefix_families_at_top_and_omits_when_none() {
        let list_app = test_app();
        let (list_text, _) = body_text(&list_app, None, "");
        assert!(list_text.contains("Prefixes"), "{list_text}");
        assert!(list_text.contains("f Filter"), "{list_text}");
        assert!(list_text.contains("b Agent"), "{list_text}");
        assert!(!list_text.contains("v View"), "{list_text}");

        let mut review_app = test_app();
        review_app.set_review_screen_for_test(DiffFocus::DiffContent);
        let (review_text, _) = body_text(&review_app, None, "");
        assert!(review_text.contains("Prefixes"), "{review_text}");
        assert!(review_text.contains("v View"), "{review_text}");
        assert!(review_text.contains("b Agent"), "{review_text}");

        // Switching to a specific category tab hides the global Prefixes header.
        let (code_text, _) = body_text(&review_app, Some(HelpCategory::Code), "");
        assert!(!code_text.contains("Prefixes"), "{code_text}");

        // Agent list has no prefixes.
        let mut agent_app = test_app();
        agent_app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Tab,
            crossterm::event::KeyModifiers::NONE,
        ));
        let (agent_text, _) = body_text(&agent_app, None, "");
        assert!(!agent_text.contains("Prefixes"), "{agent_text}");
    }

    #[test]
    fn review_help_groups_prefix_families_into_views_filter_and_agents() {
        for focus in [DiffFocus::FileList, DiffFocus::DiffContent] {
            let mut app = test_app();
            app.set_review_screen_for_test(focus);

            let (views_text, _) = body_text(&app, Some(HelpCategory::Display), "");
            assert!(views_text.contains("Views & Folding"), "{views_text}");
            for key in ["i / vi", "vc", "t / vt", "vl", "vm"] {
                assert!(
                    views_text.contains(key),
                    "Views tab lacks {key} in {focus:?}: {views_text}"
                );
            }
            assert!(!views_text.contains("fv"), "{views_text}");

            let (filter_text, _) = body_text(&app, Some(HelpCategory::Filter), "");
            assert!(
                filter_text.contains("Search, Filter & Display"),
                "{filter_text}"
            );
            for key in ["ff", "fv", "fs / fS", "p / fp"] {
                assert!(
                    filter_text.contains(key),
                    "Filter tab lacks {key} in {focus:?}: {filter_text}"
                );
            }
            assert!(!filter_text.contains("vc"), "{filter_text}");

            let (agents_text, _) = body_text(&app, Some(HelpCategory::Agents), "");
            for key in ["ba", "bw", "bl", "Alt-r / br", "bp", "H / bh", "bs"] {
                assert!(
                    agents_text.contains(key),
                    "Agents tab lacks {key} in {focus:?}: {agents_text}"
                );
            }

            let (pr_text, _) = body_text(&app, Some(HelpCategory::Pr), "");
            assert!(pr_text.contains("PR Actions"), "{pr_text}");
            assert!(!pr_text.contains("vc"), "{pr_text}");
            assert!(!pr_text.contains("bs"), "{pr_text}");
        }
    }
}
