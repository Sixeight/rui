use crate::app::{
    App,
    section_popup::{SectionMode, SectionPopup},
};
use crate::ui::popup::{
    PopupAccent, centered_rect, dim_style, input_spans, normal_style, popup_block, popup_help,
    render_popup_block, search_prompt_span, selected_style, selection_marker,
    selection_scroll_offset,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph},
};
use unicode_width::UnicodeWidthStr;

pub(super) fn draw(frame: &mut Frame, app: &App) {
    if app.active_overlay() != Some(crate::app::OverlayState::Sections) {
        return;
    }
    let Some(popup) = app.section_popup() else {
        return;
    };
    let area = app.content_area(frame.area());
    match &popup.mode {
        SectionMode::Delete(name) => draw_delete_confirm(frame, area, popup, name),
        SectionMode::Create(..) | SectionMode::Rename(_) | SectionMode::IssueUrl(_) => {
            draw_form(frame, area, popup)
        }
        SectionMode::Move { .. } | SectionMode::Manage | SectionMode::Actions(_) => {
            draw_list(frame, app, area, popup)
        }
    }
}

fn draw_delete_confirm(frame: &mut Frame, area: Rect, popup: &SectionPopup, name: &str) {
    let help = popup_help(&[("Enter", "confirm"), ("Esc", "cancel")]);
    let detail = match &popup.error {
        Some(error) => Some(Span::styled(
            error.clone(),
            Style::default().fg(super::theme::red()),
        )),
        None => Some(Span::styled(
            "PRs return to Ungrouped".to_string(),
            super::theme::muted(),
        )),
    };
    super::review_view::draw_confirmation_popup(
        frame,
        area,
        " Delete section ",
        &format!("Delete section \"{name}\"?"),
        detail,
        &help,
        48,
    );
}

fn draw_form(frame: &mut Frame, area: Rect, popup: &SectionPopup) {
    let prompt = match &popup.mode {
        SectionMode::Create(..) => "Section name:".to_string(),
        SectionMode::Rename(name) => format!("New name for {name}:"),
        SectionMode::IssueUrl(name) => format!("Issue URL for {name} (empty to remove):"),
        _ => return,
    };
    let title = format!(" {} ", popup.title());
    let help = popup_help(&[("Enter", "confirm"), ("Esc", "cancel")]);
    let popup_w = 70u16.min(area.width.saturating_sub(4));
    let inner_w = popup_w.saturating_sub(4) as usize;
    let input_rows = super::review_view::text_input_body_height(popup.text(), inner_w, 1, 3);
    let error_rows = u16::from(popup.error.is_some());
    let popup_h = (2 + 1 + input_rows + error_rows).max(5).min(area.height);

    let popup_area = centered_rect(area, popup_w, popup_h);
    super::popup::dim_backdrop(frame, area, popup_area);
    let block = popup_block(title, &help, PopupAccent::Action);
    let inner = render_popup_block(frame, popup_area, block);
    if inner.height < 2 || inner.width < 2 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(error_rows),
    ])
    .split(inner);

    let fitted_prompt = super::list::truncate_to_width(&prompt, chunks[0].width as usize);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            fitted_prompt,
            super::theme::muted(),
        ))),
        chunks[0],
    );
    let cursor = popup.input.cursor();
    super::review_view::render_text_input(
        popup.text(),
        (cursor.0, cursor.1),
        chunks[1],
        frame,
        true,
    );

    if let Some(error) = &popup.error {
        let fitted_error = super::list::truncate_to_width(error, chunks[2].width as usize);
        frame.render_widget(
            Paragraph::new(Span::styled(
                fitted_error,
                Style::default().fg(super::theme::red()),
            )),
            chunks[2],
        );
    }
}

fn draw_list(frame: &mut Frame, app: &App, area: Rect, popup: &SectionPopup) {
    let labels = app.section_popup_labels();
    let help = if popup.searching {
        popup_help(&[
            ("↑/↓", "move"),
            ("Tab", "list"),
            ("Enter", "select"),
            ("Esc", "cancel"),
        ])
    } else {
        popup_help(&[
            ("j/k", "move"),
            ("/", "search"),
            ("Enter", "select"),
            ("Esc", "cancel"),
        ])
    };
    let title = format!(" {} ", popup.title());
    let content_max = labels
        .iter()
        .map(|label| label.width() as u16 + 6)
        .max()
        .unwrap_or(0);
    let popup_w = (help.width() as u16 + 6)
        .max(title.width() as u16 + 6)
        .max(content_max)
        .clamp(54, 76)
        .min(area.width.saturating_sub(4));
    let error_rows = u16::from(popup.error.is_some());
    let desired_rows = labels.len().clamp(1, 14) as u16;
    let popup_h = (desired_rows + 2 + error_rows + 2).min(area.height.saturating_sub(2));

    let popup_area = centered_rect(area, popup_w, popup_h);
    super::popup::dim_backdrop(frame, area, popup_area);
    let block = popup_block(title, &help, PopupAccent::Info);
    let inner = render_popup_block(frame, popup_area, block);
    if inner.height < 3 || inner.width < 4 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(error_rows),
    ])
    .split(inner);

    let search_line = if popup.text().is_empty() && !popup.searching {
        Line::from(vec![
            search_prompt_span(),
            Span::styled("type / to filter", dim_style()),
        ])
    } else {
        let cursor = popup.searching.then(|| popup.cursor());
        let mut spans = vec![search_prompt_span()];
        spans.extend(input_spans(popup.text(), cursor));
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(search_line), chunks[0]);
    if popup.searching {
        let before_cursor: String = popup.text().chars().take(popup.cursor()).collect();
        let cursor_col =
            (2 + before_cursor.width()).min(chunks[0].width.saturating_sub(1) as usize);
        frame.set_cursor_position((chunks[0].x + cursor_col as u16, chunks[0].y));
    }

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(chunks[1].width as usize),
            super::theme::separator(),
        ))),
        chunks[1],
    );

    let list_rows = chunks[2].height as usize;
    app.set_popup_list_rows(list_rows);
    if labels.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("No matching items", dim_style())),
            chunks[2],
        );
    } else {
        let offset = selection_scroll_offset(0, popup.index, labels.len(), list_rows);
        let items: Vec<_> = labels
            .iter()
            .enumerate()
            .skip(offset)
            .take(list_rows)
            .map(|(index, label)| {
                let selected = index == popup.index;
                let style = if selected {
                    selected_style(PopupAccent::Info)
                } else {
                    normal_style()
                };
                let item = ListItem::new(Line::from(Span::styled(
                    format!("{}{label}", selection_marker(selected)),
                    style,
                )));
                if selected {
                    item.style(Style::default().bg(super::theme::selected_row_bg()))
                } else {
                    item
                }
            })
            .collect();
        frame.render_widget(List::new(items), chunks[2]);
        super::scrollbar::render_border_scrollbar(
            frame,
            popup_area,
            labels.len(),
            list_rows,
            offset,
            true,
        );
    }

    if let Some(error) = &popup.error {
        let fitted_error = super::list::truncate_to_width(error, chunks[3].width as usize);
        frame.render_widget(
            Paragraph::new(Span::styled(
                fitted_error,
                Style::default().fg(super::theme::red()),
            )),
            chunks[3],
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::local::LocalRepo;
    use crate::types::PullRequest;
    use crate::ui::theme;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, style::Modifier};
    use std::path::PathBuf;

    fn test_app() -> App {
        let mut app = App::new_test(LocalRepo {
            root: PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_pull_requests_for_test(vec![PullRequest::for_test("owner", "repo", 1)]);
        app
    }

    fn key(app: &mut App, code: KeyCode) {
        app.handle_key_for_test(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn type_text(app: &mut App, text: &str) {
        for ch in text.chars() {
            key(app, KeyCode::Char(ch));
        }
    }

    fn draw_buffer(app: &App, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, app))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn buffer_rows(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn find_substring_cell(buf: &Buffer, needle: &str) -> Option<(u16, u16)> {
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width)
                .map(|x| buf.cell((x, y)).unwrap().symbol())
                .collect();
            if let Some(byte_idx) = row.find(needle) {
                let x = row[..byte_idx].chars().count() as u16;
                return Some((x, y));
            }
        }
        None
    }

    #[test]
    fn section_create_input_renders_without_underline_and_matches_action_form_style() {
        let mut app = test_app();
        key(&mut app, KeyCode::Char('S'));
        // In Manage with only Later + "+ Create section", move to "+ Create section"
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "Devices");

        let buf = draw_buffer(&app, 90, 20);
        let text = buffer_rows(&buf).join("\n");

        assert!(text.contains("Create section"), "{text}");
        assert!(text.contains("Section name:"), "{text}");
        let (x, y) = find_substring_cell(&buf, "Devices").expect("typed text should render");
        for dx in 0.."Devices".len() as u16 {
            let cell = buf.cell((x + dx, y)).unwrap();
            assert!(
                !cell.modifier.contains(Modifier::UNDERLINED),
                "typed character {:?} at ({}, {}) should not be underlined",
                cell.symbol(),
                x + dx,
                y
            );
            assert_eq!(cell.fg, theme::white());
        }
        let caret = buf.cell((x + "Devices".len() as u16, y)).unwrap();
        assert_eq!(caret.bg, theme::white());
        assert_eq!(caret.fg, theme::palette().caret_fg);

        // Action popup border uses yellow accent
        let (bx, by) =
            find_substring_cell(&buf, "╭ Create section").expect("popup top-left border");
        assert_eq!(buf.cell((bx, by)).unwrap().fg, theme::yellow());
    }

    #[test]
    fn section_search_keeps_prompt_separator_and_avoids_underline() {
        let mut app = test_app();
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "Lat");

        let buf = draw_buffer(&app, 90, 20);
        let text = buffer_rows(&buf).join("\n");

        let (x, y) = find_substring_cell(&buf, "/ Lat")
            .unwrap_or_else(|| panic!("expected `/ Lat` search prompt, got:\n{text}"));
        assert_eq!(buf.cell((x, y)).unwrap().fg, theme::yellow());
        for dx in 2..5u16 {
            let cell = buf.cell((x + dx, y)).unwrap();
            assert!(
                !cell.modifier.contains(Modifier::UNDERLINED),
                "search char {:?} should not be underlined",
                cell.symbol()
            );
            assert_eq!(cell.fg, theme::white());
        }
        // Horizontal separator below search row (same as Actions and Labels popups)
        let sep_row: String = (0..buf.area.width)
            .map(|cx| buf.cell((cx, y + 1)).unwrap().symbol())
            .collect();
        assert!(
            sep_row.contains("────"),
            "expected separator row below search bar, got: {sep_row:?}"
        );

        // Exiting search mode with Tab keeps the query styled as active text without caret
        key(&mut app, KeyCode::Tab);
        let buf_after = draw_buffer(&app, 90, 20);
        let (ax, ay) = find_substring_cell(&buf_after, "/ Lat").expect("query stays visible");
        assert_eq!(buf_after.cell((ax + 2, ay)).unwrap().fg, theme::white());
        assert_ne!(buf_after.cell((ax + 5, ay)).unwrap().bg, theme::white());
    }

    #[test]
    fn section_rename_and_issue_url_forms_place_cursor_at_end_and_show_prompts() {
        let mut app = test_app();
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "Devices");
        key(&mut app, KeyCode::Enter);

        // Reopen manager -> Devices -> Rename section
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "2");

        let buf = draw_buffer(&app, 90, 20);
        let text = buffer_rows(&buf).join("\n");
        assert!(text.contains("New name for Devices:"), "{text}");
        assert!(
            text.contains("Devices2"),
            "typing should append at end of existing name:\n{text}"
        );

        // Esc, reopen -> Devices -> Edit issue URL
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Enter);

        let url_buf = draw_buffer(&app, 90, 20);
        let url_text = buffer_rows(&url_buf).join("\n");
        assert!(url_text.contains("Edit issue URL"), "{url_text}");
        assert!(
            url_text.contains("Issue URL for Devices (empty to remove):"),
            "{url_text}"
        );
    }

    #[test]
    fn section_delete_uses_confirmation_popup_layout() {
        let mut app = test_app();
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "Devices");
        key(&mut app, KeyCode::Enter);

        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Enter);
        // Actions: Rename, Edit issue URL, Move up, Move down, Delete
        for _ in 0..4 {
            key(&mut app, KeyCode::Char('j'));
        }
        key(&mut app, KeyCode::Enter);

        let buf = draw_buffer(&app, 90, 20);
        let text = buffer_rows(&buf).join("\n");
        assert!(text.contains("Delete section"), "{text}");
        assert!(text.contains("Delete section \"Devices\"?"), "{text}");
        assert!(text.contains("PRs return to Ungrouped"), "{text}");
        let (bx, by) = find_substring_cell(&buf, "╭ Delete section").expect("popup border");
        assert_eq!(buf.cell((bx, by)).unwrap().fg, theme::yellow());
    }

    #[test]
    fn section_form_shows_validation_error_in_red_and_ignores_newline_keys() {
        let mut app = test_app();
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "Devices");
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        key(&mut app, KeyCode::Enter);

        // Attempt to create duplicate section name
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "Devices");
        key(&mut app, KeyCode::Enter);

        let buf = draw_buffer(&app, 90, 20);
        let text = buffer_rows(&buf).join("\n");
        let error = app
            .section_popup()
            .and_then(|p| p.error.as_deref())
            .expect("duplicate name should set error");
        let (ex, ey) = find_substring_cell(&buf, error)
            .unwrap_or_else(|| panic!("expected error `{error}` in:\n{text}"));
        assert_eq!(buf.cell((ex, ey)).unwrap().fg, theme::red());
        assert_eq!(app.section_popup().unwrap().input.lines().len(), 1);
    }

    #[test]
    fn section_popup_survives_tiny_terminals_in_all_modes() {
        let mut app = test_app();
        key(&mut app, KeyCode::Char('S'));
        let _ = draw_buffer(&app, 10, 4);
        key(&mut app, KeyCode::Char('j'));
        key(&mut app, KeyCode::Enter);
        let _ = draw_buffer(&app, 10, 4);
    }
}
