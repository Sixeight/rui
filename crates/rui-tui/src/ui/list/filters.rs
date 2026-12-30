use super::*;

pub(super) fn list_header_right_spans(app: &App) -> Vec<Span<'static>> {
    let mut right = Vec::new();
    if let Some(age) = app.pr_list_stale_label() {
        right.push(Span::styled("stale ", super::theme::muted()));
        right.push(Span::styled(
            format!("{age} "),
            Style::default().fg(super::theme::yellow()),
        ));
    }
    right
}

pub(super) fn list_panel_sort_spans(app: &App) -> Vec<Span<'static>> {
    vec![
        Span::styled(" sort ", super::theme::muted()),
        Span::styled(
            format!("{}{} ", app.sort_key().label(), app.sort_dir().icon()),
            Style::default().fg(super::theme::text_body()),
        ),
    ]
}

pub(super) fn fit_list_panel_title_spans(
    mut spans: Vec<Span<'static>>,
    max_width: usize,
) -> Vec<Span<'static>> {
    while spans_width(&spans) > max_width {
        let Some(field_start) = spans
            .iter()
            .rposition(|span| span.content == super::theme::VERTICAL_SEPARATOR)
        else {
            break;
        };
        spans.truncate(field_start);
    }
    spans
}

pub(super) fn list_panel_title_spans(app: &App, max_width: usize) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(
        " Pull Requests",
        Style::default()
            .fg(super::theme::white())
            .add_modifier(Modifier::BOLD),
    )];
    let chips = list_filter_chip_spans(app);
    spans.extend(chips);
    spans = fit_list_panel_title_spans(spans, max_width.saturating_sub(1));
    spans.push(Span::raw(" "));
    spans
}

pub(super) fn list_filter_chip_spans(app: &App) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let owner_filter = app.pr_owner_filter();
    if app.show_pr_history() {
        spans.extend(crate::ui::title_filter_chip(
            "history: all states",
            crate::ui::theme::magenta(),
        ));
    }
    if !owner_filter.is_all() {
        use crate::types::PrOwnerKind;
        let values = [
            (
                PrOwnerKind::Requested,
                "requested",
                crate::ui::theme::yellow(),
            ),
            (PrOwnerKind::Mine, "mine", crate::ui::theme::magenta()),
            (PrOwnerKind::Involved, "involved", crate::ui::theme::link()),
            (PrOwnerKind::Other, "other", crate::ui::theme::dark_gray()),
        ]
        .into_iter()
        .filter_map(|(kind, label, color)| {
            owner_filter
                .0
                .contains(&kind)
                .then_some((label.to_string(), color))
        })
        .collect::<Vec<_>>();
        let mut parts = vec![("owner ".to_string(), crate::ui::theme::text_muted())];
        for (index, (label, color)) in values.into_iter().enumerate() {
            if index > 0 {
                parts.push((", ".to_string(), crate::ui::theme::text_muted()));
            }
            parts.push((label, color));
        }
        spans.extend(crate::ui::title_filter_chip_parts(parts));
    }
    match app.draft_filter() {
        crate::types::DraftFilter::All => {}
        crate::types::DraftFilter::Open => {
            spans.extend(crate::ui::title_filter_chip(
                "Open only",
                crate::ui::theme::green(),
            ));
        }
        crate::types::DraftFilter::Draft => {
            spans.extend(crate::ui::title_filter_chip(
                "Draft only",
                crate::ui::theme::dark_gray(),
            ));
        }
    }
    if app.attention_filter() != crate::types::AttentionFilter::All {
        spans.extend(crate::ui::title_filter_chip(
            &format!("Attention {}", app.attention_filter().label()),
            crate::ui::theme::yellow(),
        ));
    }
    if !app.hide_muted() {
        spans.extend(crate::ui::title_filter_chip(
            "Muted",
            crate::ui::theme::dark_gray(),
        ));
    }
    if !app.ci_filter().is_all() {
        let filter = app.ci_filter();
        let mut values = Vec::new();
        if filter.contains(crate::types::CiState::Passed) {
            values.push((
                super::icons::ci_filter_chip_icon(crate::types::CiState::Passed).to_string(),
                crate::ui::theme::green(),
            ));
        }
        if filter.contains(crate::types::CiState::Failed) {
            values.push((
                super::icons::ci_filter_chip_icon(crate::types::CiState::Failed).to_string(),
                crate::ui::theme::red(),
            ));
        }
        if filter.contains(crate::types::CiState::Pending) {
            values.push((
                super::icons::ci_filter_chip_icon(crate::types::CiState::Pending).to_string(),
                crate::ui::theme::yellow(),
            ));
        }
        let mut parts = vec![("CI ".to_string(), crate::ui::theme::text_muted())];
        for (index, (value, color)) in values.into_iter().enumerate() {
            if index > 0 {
                parts.push((", ".to_string(), crate::ui::theme::text_muted()));
            }
            parts.push((value, color));
        }
        spans.extend(crate::ui::title_filter_chip_parts(parts));
    }
    spans
}

pub(super) fn empty_pr_list_lines(
    tick: usize,
    owner_filter_is_all: bool,
    show_pr_history: bool,
) -> Vec<Line<'static>> {
    let mut lines = super::mascot_lines_mood(tick, super::MascotMood::Happy);
    lines.push(Line::raw(""));
    let (heading, subtitle, hints): (&str, Option<&str>, Vec<(&str, &str)>) = if show_pr_history {
        (
            "No PR history found.",
            None,
            vec![("fh", "open PRs"), ("O", "open by URL")],
        )
    } else if owner_filter_is_all {
        (
            "No open pull requests.",
            None,
            vec![
                ("fh", "my history"),
                ("O", "open by URL"),
                ("Ctrl-r", "refresh"),
            ],
        )
    } else {
        (
            "All clear! No review requests.",
            Some("Showing PRs you're involved in"),
            vec![
                ("fo", "all open PRs"),
                ("fh", "history"),
                ("O", "open by URL"),
            ],
        )
    };
    lines.push(Line::from(Span::styled(
        heading,
        Style::default().fg(crate::ui::theme::green()),
    )));
    if let Some(subtitle) = subtitle {
        lines.push(Line::from(Span::styled(subtitle, super::theme::muted())));
    }
    lines.push(Line::raw(""));
    let mut hint_spans = Vec::new();
    for (idx, (key, label)) in hints.into_iter().enumerate() {
        if idx > 0 {
            hint_spans.push(Span::raw("   "));
        }
        hint_spans.push(Span::styled(
            format!("{key} "),
            Style::default()
                .fg(super::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ));
        hint_spans.push(Span::styled(label, super::theme::muted()));
    }
    lines.push(Line::from(hint_spans));
    lines
}

pub(super) fn draw_filtered_empty_pr_list(frame: &mut Frame, app: &App, area: Rect) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let total = app.pull_requests().len();
    let heading = if !app.search_query().is_empty() {
        format!("No pull requests matching \"{}\"", app.search_query())
    } else {
        "No pull requests match the active filters".to_string()
    };
    let subtitle = format!("{total} pull request(s) hidden by current filters");

    let mut hints: Vec<(&str, &str)> = Vec::new();
    if !app.search_query().is_empty() {
        hints.push(("Esc", "clear search"));
    }
    hints.push(("f", "filter menu"));
    hints.push(("fo", "owner"));
    hints.push(("fa", "attention"));
    hints.push(("fd", "draft"));

    let mut hint_spans = Vec::new();
    for (idx, (key, label)) in hints.into_iter().enumerate() {
        if idx > 0 {
            hint_spans.push(Span::raw("   "));
        }
        hint_spans.push(Span::styled(
            format!("{key} "),
            Style::default()
                .fg(super::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ));
        hint_spans.push(Span::styled(label, super::theme::muted()));
    }

    let lines = vec![
        Line::from(vec![
            Span::styled(
                "! ",
                Style::default()
                    .fg(super::theme::yellow())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                heading,
                Style::default()
                    .fg(super::theme::white())
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(subtitle, super::theme::muted())),
        Line::raw(""),
        Line::from(hint_spans),
    ];
    let pad = area.height.saturating_sub(lines.len() as u16) / 2;
    let centered = Rect::new(
        area.x,
        area.y + pad,
        area.width,
        area.height.saturating_sub(pad),
    );
    frame.render_widget(
        Paragraph::new(Text::from(lines)).alignment(Alignment::Center),
        centered,
    );
}
