use super::*;

#[cfg(test)]
pub(super) fn merge_popup_help_line(popup_w: u16, posts_comment: bool) -> String {
    merge_popup_help_line_with_stack(popup_w, posts_comment, false)
}

pub(super) fn merge_popup_help_line_with_stack(
    popup_w: u16,
    posts_comment: bool,
    has_stack_toggle: bool,
) -> String {
    if posts_comment {
        return fit_popup_help(
            popup_w,
            &[
                &[
                    ("Tab/S-Tab", "snippets"),
                    ("Enter", "post"),
                    ("S-Ent/C-J", "newline"),
                    ("A-E", "editor"),
                    ("Esc", "cancel"),
                ],
                &[
                    ("Tab", "snippets"),
                    ("Enter", "post"),
                    ("C-J", "newline"),
                    ("A-E", "editor"),
                    ("Esc", "cancel"),
                ],
                &[("Enter", "post"), ("C-J", "nl"), ("Esc", "cancel")],
            ],
        );
    }
    if has_stack_toggle {
        return fit_popup_help(
            popup_w,
            &[
                &[
                    ("Tab/S-Tab", "snippets/options"),
                    ("A-S", "stack"),
                    ("Enter", "merge"),
                    ("S-Ent/C-J", "newline"),
                    ("A-E", "editor"),
                    ("Esc", "cancel"),
                ],
                &[
                    ("Tab", "options"),
                    ("A-S", "stack"),
                    ("Enter", "merge"),
                    ("C-J", "newline"),
                    ("A-E", "edit"),
                    ("Esc", "cancel"),
                ],
                &[
                    ("Tab", "options"),
                    ("A-S", "stack"),
                    ("Enter", "merge"),
                    ("C-J", "nl"),
                    ("Esc", "cancel"),
                ],
                &[
                    ("Tab", "options"),
                    ("Enter", "merge"),
                    ("C-J", "nl"),
                    ("Esc", "cancel"),
                ],
                &[("Enter", "merge"), ("C-J", "nl"), ("Esc", "cancel")],
            ],
        );
    }
    fit_popup_help(
        popup_w,
        &[
            &[
                ("Tab/S-Tab", "snippets/options"),
                ("Enter", "merge"),
                ("S-Ent/C-J", "newline"),
                ("A-E", "editor"),
                ("Esc", "cancel"),
            ],
            &[
                ("Tab", "options"),
                ("Enter", "merge"),
                ("C-J", "newline"),
                ("A-E", "edit"),
                ("Esc", "cancel"),
            ],
            // Tab outranks the editor hint: it is how the method is reached.
            &[
                ("Tab", "options"),
                ("Enter", "merge"),
                ("C-J", "nl"),
                ("Esc", "cancel"),
            ],
            &[("Enter", "merge"), ("C-J", "nl"), ("Esc", "cancel")],
        ],
    )
}

pub(super) fn merge_popup_accent(has_other_author: bool) -> PopupAccent {
    if has_other_author {
        PopupAccent::Error
    } else {
        PopupAccent::Merge
    }
}

pub(crate) fn draw_merge_popup(frame: &mut Frame, app: &App) {
    let area = app.content_area(frame.area());
    let (popup_w, _) = large_popup_size(area);
    let inner_w = large_popup_inner_width(area);
    let posts_comment = app.merge_posts_comment();
    let merge_body = app.merge_body();
    let body_h = text_input::body_height(&merge_body, inner_w, 3, 8);
    let scope_options = app.merge_popup_scope_options();
    let other_author_warnings = if posts_comment {
        Vec::new()
    } else {
        app.merge_other_author_warnings()
    };
    let wrapped_other_warnings: Vec<Line<'static>> = {
        let total = other_author_warnings.len();
        other_author_warnings
            .into_iter()
            .enumerate()
            .flat_map(|(idx, line)| {
                let style = if idx == 0 {
                    Style::default()
                        .fg(crate::ui::theme::red())
                        .add_modifier(Modifier::BOLD)
                } else if idx + 1 == total {
                    Style::default().fg(crate::ui::theme::yellow())
                } else {
                    normal_style().add_modifier(Modifier::BOLD)
                };
                wrap_line(Line::from(Span::styled(line, style)), inner_w)
            })
            .collect()
    };
    let has_other_author = !wrapped_other_warnings.is_empty();
    let stack_warnings = if posts_comment {
        Vec::new()
    } else {
        app.merge_stack_warnings()
    };
    let other_warning_rows = if has_other_author {
        wrapped_other_warnings.len() as u16 + 1
    } else {
        0
    };
    let scope_rows = u16::from(scope_options.is_some());
    let extra_rows = stack_warnings.len() as u16;
    let method_rows = u16::from(!posts_comment);
    let popup_h = (other_warning_rows + body_h + scope_rows + method_rows + extra_rows + 2)
        .min(area.height.saturating_sub(4));
    let title = app.merge_popup_title();
    let help = merge_popup_help_line_with_stack(
        popup_w,
        posts_comment,
        app.merge_popup_has_stack_toggle(),
    );
    let accent = merge_popup_accent(has_other_author);
    let inner = render_popup_shell(frame, area, popup_w, popup_h, title, &help, accent);

    let mut row_constraints = Vec::new();
    if has_other_author {
        row_constraints.push(Constraint::Length(wrapped_other_warnings.len() as u16));
        row_constraints.push(Constraint::Length(1));
    }
    row_constraints.push(Constraint::Length(body_h));
    if scope_options.is_some() {
        row_constraints.push(Constraint::Length(1));
    }
    if !posts_comment {
        row_constraints.push(Constraint::Length(1));
    }
    for _ in &stack_warnings {
        row_constraints.push(Constraint::Length(1));
    }
    let chunks = Layout::vertical(row_constraints).split(inner);

    let mut row = 0;
    if has_other_author {
        frame.render_widget(Paragraph::new(wrapped_other_warnings), chunks[row]);
        row += 2;
    }

    let show_body_cursor = app.merge_focus() == MergeFocus::Body;
    render_text_input(
        &merge_body,
        app.merge_body_cursor(),
        chunks[row],
        frame,
        show_body_cursor,
    );
    row += 1;

    if posts_comment {
        return;
    }

    if let Some((single_label, stack_label, merge_stack)) = scope_options {
        let scopes = [
            (single_label, !merge_stack, MergeFocus::ScopeSingle),
            (stack_label, merge_stack, MergeFocus::ScopeStack),
        ];
        let mut scope_spans: Vec<Span> = Vec::new();
        for (i, (label, is_selected, focus)) in scopes.into_iter().enumerate() {
            if i > 0 {
                scope_spans.push(Span::raw("   "));
            }
            let is_focused = app.merge_focus() == focus;
            let style = if is_focused {
                focused_chip_style(accent)
            } else if is_selected {
                selected_style(accent)
            } else {
                dim_style()
            };
            let prefix = selection_marker(is_selected);
            scope_spans.push(Span::styled(format!("{prefix}{label}"), style));
        }
        frame.render_widget(Paragraph::new(Line::from(scope_spans)), chunks[row]);
        row += 1;
    }

    let methods = [
        (MergeMethod::Squash, MergeFocus::MethodSquash),
        (MergeMethod::Merge, MergeFocus::MethodMerge),
        (MergeMethod::Rebase, MergeFocus::MethodRebase),
    ];
    let mut method_spans: Vec<Span> = Vec::new();
    for (i, (method, focus)) in methods.iter().enumerate() {
        if i > 0 {
            method_spans.push(Span::raw("   "));
        }
        let is_focused = app.merge_focus() == *focus;
        let is_selected = *method == app.merge_method();
        let style = if is_focused {
            focused_chip_style(accent)
        } else if is_selected {
            selected_style(accent)
        } else {
            dim_style()
        };
        let prefix = selection_marker(is_selected);
        method_spans.push(Span::styled(format!("{prefix}{}", method.display()), style));
    }
    frame.render_widget(Paragraph::new(Line::from(method_spans)), chunks[row]);
    row += 1;

    for (i, warning) in stack_warnings.into_iter().enumerate() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                warning,
                Style::default()
                    .fg(crate::ui::theme::yellow())
                    .add_modifier(Modifier::BOLD),
            ))),
            chunks[row + i],
        );
    }
}
