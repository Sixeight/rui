use crate::app::App;
use crate::ui::popup::{
    PopupAccent, normal_style, popup_help, render_popup_shell_with_area, selected_style,
    selection_marker, selection_scroll_offset,
};
use ratatui::{
    Frame,
    text::{Line, Span},
    widgets::{List, ListItem},
};
use unicode_width::UnicodeWidthStr;

pub(crate) fn draw(frame: &mut Frame, app: &App) {
    let Some(popup) = app.fetch_remote_popup() else {
        return;
    };
    let labels = app.fetch_remote_popup_labels();
    let help = popup_help(&[("j/k", "move"), ("Enter", "select"), ("Esc", "cancel")]);
    let area = app.content_area(frame.area());
    let content_width = labels.iter().map(|label| label.width()).max().unwrap_or(0) as u16 + 4;
    let width = content_width
        .max(help.width() as u16 + 2)
        .max(36)
        .min(area.width.saturating_sub(4).max(1));
    let height = (labels.len() as u16 + 2).min(area.height.saturating_sub(2).max(3));
    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        width,
        height,
        " Fetch PR from remote ",
        &help,
        PopupAccent::Info,
    );
    let visible = inner.height as usize;
    let offset =
        selection_scroll_offset(app.popup_list_scroll(), popup.index, labels.len(), visible);
    app.set_popup_list_scroll(offset);
    app.set_popup_list_rows(visible);
    let items = labels
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible)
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
                item.style(ratatui::style::Style::default().bg(super::theme::selected_row_bg()))
            } else {
                item
            }
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), inner);
    super::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        labels.len(),
        visible,
        offset,
        true,
    );
}
