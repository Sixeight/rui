use super::*;

pub(super) fn list_action_accent(label: &str) -> Color {
    if label.starts_with("Approve") || label.starts_with("Mark ready") {
        crate::ui::theme::green()
    } else if label.starts_with("Merge") {
        crate::ui::theme::magenta()
    } else if label.starts_with("Close PR") || label.starts_with("Stop background") {
        crate::ui::theme::red()
    } else if label.starts_with("Rerun")
        || label.starts_with("Re-request")
        || label.starts_with("Convert to draft")
        || label.starts_with("Disable Auto")
    {
        crate::ui::theme::yellow()
    } else {
        crate::ui::theme::cyan()
    }
}

pub(crate) fn draw_list_action_popup(frame: &mut Frame, app: &App) {
    let actions = app.available_list_actions();
    let visible_indices = app.list_action_visible_indices();
    let target_summary = app.list_action_target_summary();
    let help = if app.list_action_searching() {
        popup_help(&[
            ("↑/↓", "move"),
            ("Tab", "list"),
            ("Enter", "run"),
            ("Esc", "close"),
        ])
    } else {
        popup_help(&[
            ("j/k", "move"),
            ("/", "search"),
            ("Enter", "run"),
            ("Esc", "close"),
        ])
    };
    let area = app.content_area(frame.area());
    let content_max = actions
        .iter()
        .map(|label| label.width() as u16 + 8)
        .max()
        .unwrap_or(0);
    let popup_w = (help.width() as u16 + 6)
        .max(content_max)
        .max(48)
        .min(area.width.saturating_sub(4));
    let header_rows: u16 = if target_summary.is_some() { 3 } else { 2 };
    let popup_h = (visible_indices.len().max(1) as u16 + header_rows + 2).min(area.height);
    let title = format!(" Actions · {}/{} ", visible_indices.len(), actions.len());
    let popup_area = crate::ui::popup::centered_rect(area, popup_w, popup_h);
    crate::ui::popup::dim_backdrop(frame, area, popup_area);
    let block = crate::ui::popup::popup_block(title, &help, PopupAccent::Info);
    let inner = crate::ui::popup::render_popup_block(frame, popup_area, block);
    if inner.height < 2 || inner.width < 4 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(u16::from(target_summary.is_some())),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(inner);

    if let Some(summary) = target_summary {
        let fitted = truncate_to_width(&summary, chunks[0].width as usize);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(fitted, crate::ui::theme::muted()))),
            chunks[0],
        );
    }

    let search_line = if app.list_action_search().is_empty() && !app.list_action_searching() {
        Line::from(vec![
            crate::ui::popup::search_prompt_span(),
            Span::styled("type / to filter", crate::ui::popup::dim_style()),
        ])
    } else {
        let cursor = app
            .list_action_searching()
            .then(|| app.list_action_search().chars().count());
        let mut spans = vec![crate::ui::popup::search_prompt_span()];
        spans.extend(crate::ui::popup::input_spans(
            app.list_action_search(),
            cursor,
        ));
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(search_line), chunks[1]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(chunks[2].width as usize),
            super::theme::separator(),
        ))),
        chunks[2],
    );

    if visible_indices.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "No matching actions",
                crate::ui::popup::dim_style(),
            )),
            chunks[3],
        );
        return;
    }
    let selected = app.list_action_popup_index();
    let offset = crate::ui::popup::selection_scroll_offset(
        0,
        selected,
        visible_indices.len(),
        chunks[3].height as usize,
    );
    app.set_popup_list_rows(chunks[3].height as usize);
    let items = visible_indices
        .iter()
        .enumerate()
        .skip(offset)
        .take(chunks[3].height as usize)
        .map(|(index, action_index)| {
            let is_selected = index == selected;
            let label = actions[*action_index];
            let accent = list_action_accent(label);
            let marker = selection_marker(is_selected);
            let marker_style = if is_selected {
                Style::default().fg(accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let label_style = if is_selected {
                Style::default().fg(accent).add_modifier(Modifier::BOLD)
            } else if accent == crate::ui::theme::red() {
                Style::default().fg(crate::ui::theme::red())
            } else {
                normal_style()
            };
            let item = ListItem::new(Line::from(vec![
                Span::styled(marker, marker_style),
                Span::styled(label, label_style),
            ]));
            if is_selected {
                item.style(Style::default().bg(crate::ui::theme::selected_row_bg()))
            } else {
                item
            }
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), chunks[3]);
    super::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        visible_indices.len(),
        chunks[3].height as usize,
        offset,
        true,
    );
}

pub(super) fn draw_url_input_popup(frame: &mut Frame, app: &App) {
    let area = app.content_area(frame.area());
    let popup_w = 70u16.min(area.width.saturating_sub(4));
    let popup_h: u16 = 5;
    let help = popup_help(&[("Enter", "confirm"), ("Esc", "cancel")]);
    let inner = render_popup_shell(
        frame,
        area,
        popup_w,
        popup_h,
        " Open PR ",
        &help,
        PopupAccent::Action,
    );

    let label = Line::from(Span::styled(
        "URL, owner/repo#N, #N, or number:",
        Style::default().fg(crate::ui::theme::dark_gray()),
    ));
    let text = app.url_input_text();
    let cur = app.url_input_cursor();
    let input_line = Line::from(crate::ui::popup::input_spans(text, Some(cur)));

    let chunks = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).split(inner);
    frame.render_widget(Paragraph::new(label), chunks[0]);
    frame.render_widget(Paragraph::new(input_line), chunks[1]);
}

pub(super) fn draw_owner_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::PrOwnerKind;

    let pending = app.owner_filter_popup_pending();
    let config_filter = app.config_owner_filter();
    let default_label = if config_filter.is_all() {
        "Default (all)".to_string()
    } else {
        let parts = [
            (PrOwnerKind::Requested, "requested"),
            (PrOwnerKind::Mine, "mine"),
            (PrOwnerKind::Involved, "involved"),
            (PrOwnerKind::Other, "other"),
        ]
        .into_iter()
        .filter_map(|(kind, name)| config_filter.0.contains(&kind).then_some(name))
        .collect::<Vec<_>>();
        format!("Default ({})", parts.join(", "))
    };
    let mut options = vec![FilterPopupOption {
        label: default_label,
        color: crate::ui::theme::cyan(),
        active: pending == config_filter,
    }];
    options.extend(App::OWNER_FILTER_OPTIONS.iter().map(|(_, label, kind)| {
        let color = match kind {
            PrOwnerKind::Requested => crate::ui::theme::yellow(),
            PrOwnerKind::Mine => crate::ui::theme::magenta(),
            PrOwnerKind::Involved => super::theme::link(),
            PrOwnerKind::Other => crate::ui::theme::dark_gray(),
        };
        FilterPopupOption {
            label: label.to_string(),
            color,
            active: pending.is_all() || pending.0.contains(kind),
        }
    }));
    let help = popup_help(&[
        ("j/k", "move"),
        ("Enter", "only"),
        ("Space/r/m/i/o", "toggle"),
        ("Esc", "close"),
        ("d", "default"),
        ("a", "all"),
    ]);
    let (scroll, rows) = draw_filter_popup_with_help(
        frame,
        app.content_area(frame.area()),
        " Owner Filter ",
        38,
        &options,
        app.owner_filter_popup_index(),
        app.popup_list_scroll(),
        &help,
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

pub(super) fn draw_ci_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::CiState;

    let pending = app.ci_filter_popup_pending();
    let options = App::CI_FILTER_OPTIONS
        .iter()
        .map(|(label, state)| {
            let color = match state {
                None => crate::ui::theme::white(),
                Some(CiState::Passed) => crate::ui::theme::green(),
                Some(CiState::Failed) => crate::ui::theme::red(),
                Some(CiState::Pending) => crate::ui::theme::yellow(),
            };
            FilterPopupOption {
                label: (*label).to_string(),
                color,
                active: state.map_or_else(
                    || pending.is_all(),
                    |state| !pending.is_all() && pending.contains(state),
                ),
            }
        })
        .collect::<Vec<_>>();
    let (scroll, rows) = draw_filter_popup(
        frame,
        app.content_area(frame.area()),
        " CI Filter ",
        28,
        &options,
        app.ci_filter_popup_index(),
        true,
        app.popup_list_scroll(),
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

pub(super) fn draw_draft_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::DraftFilter;

    let current = app.draft_filter();
    let options = App::DRAFT_FILTER_OPTIONS
        .iter()
        .map(|(label, filter)| {
            let color = match filter {
                DraftFilter::All => crate::ui::theme::white(),
                DraftFilter::Open => crate::ui::theme::green(),
                DraftFilter::Draft => crate::ui::theme::dark_gray(),
            };
            FilterPopupOption {
                label: (*label).to_string(),
                color,
                active: current == *filter,
            }
        })
        .collect::<Vec<_>>();
    let (scroll, rows) = draw_filter_popup(
        frame,
        app.content_area(frame.area()),
        " Draft Filter ",
        28,
        &options,
        app.draft_filter_popup_index(),
        false,
        app.popup_list_scroll(),
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}

pub(super) fn draw_attention_filter_popup(frame: &mut Frame, app: &App) {
    use crate::types::AttentionFilter;

    let current = app.attention_filter();
    let options = App::ATTENTION_FILTER_OPTIONS
        .iter()
        .map(|(label, filter)| {
            let color = match filter {
                AttentionFilter::All => crate::ui::theme::white(),
                AttentionFilter::Actionable => crate::ui::theme::yellow(),
                AttentionFilter::Ready => crate::ui::theme::green(),
                AttentionFilter::Waiting => crate::ui::theme::blue(),
                AttentionFilter::Parked => crate::ui::theme::dark_gray(),
            };
            FilterPopupOption {
                label: (*label).to_string(),
                color,
                active: current == *filter,
            }
        })
        .collect::<Vec<_>>();
    let (scroll, rows) = draw_filter_popup(
        frame,
        app.content_area(frame.area()),
        " Attention Filter ",
        30,
        &options,
        app.attention_filter_popup_index(),
        false,
        app.popup_list_scroll(),
    );
    app.set_popup_list_scroll(scroll);
    app.set_popup_list_rows(rows);
}
