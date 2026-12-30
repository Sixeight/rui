use super::*;

pub(super) const URL_SELECTOR_RIGHT_PADDING: u16 = 2;

pub(in super::super) fn draw_global_search_popup(frame: &mut Frame, app: &App) {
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

pub(in super::super) fn draw_url_selector(frame: &mut Frame, app: &App) {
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

pub(super) fn url_selector_display_value(value: &str) -> &str {
    value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
        .unwrap_or(value)
}

pub(super) fn url_selector_display_label(item: &crate::app::UrlSelectorItem) -> &str {
    if item.label == item.display_value {
        "URL"
    } else {
        &item.label
    }
}

pub(super) fn url_selector_popup_width(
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

pub(super) fn url_selector_body_area(inner: Rect) -> Rect {
    let right_padding = URL_SELECTOR_RIGHT_PADDING.min(inner.width);
    Rect::new(
        inner.x,
        inner.y,
        inner.width.saturating_sub(right_padding),
        inner.height,
    )
}

pub(super) fn url_selector_label_cell(label: &str, column_width: usize) -> (String, usize) {
    let label = truncate_str(label, column_width);
    let padding = column_width.saturating_sub(super::helpers::display_width(&label));
    (label, padding)
}

pub(super) fn truncate_url_middle(value: &str, max_width: usize) -> String {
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

pub(in super::super) fn draw_definition_selector(frame: &mut Frame, app: &App) {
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

pub(in super::super) fn draw_reference_selector(frame: &mut Frame, app: &App) {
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

pub(super) fn related_selector_areas(inner: Rect, item_count: usize) -> (Rect, Rect) {
    if inner.height < 4 {
        return (inner, Rect::default());
    }
    let list_height = (item_count as u16).clamp(1, 6);
    let areas =
        Layout::vertical([Constraint::Length(list_height), Constraint::Min(3)]).split(inner);
    (areas[0], areas[1])
}

pub(super) fn draw_related_preview(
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

pub(super) fn symbol_outline_search_line(app: &App) -> Line<'static> {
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
pub(super) fn signature_spans(
    text: String,
    name: &str,
    base: Style,
    emphasis: Style,
) -> Vec<Span<'static>> {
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

pub(in super::super) fn draw_symbol_outline(frame: &mut Frame, app: &App) {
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

pub(in super::super) fn draw_reaction_selector(frame: &mut Frame, app: &App) {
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
