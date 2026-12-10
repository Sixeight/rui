use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use ratatui_image::{Resize, picker::ProtocolType};

use crate::app::{App, ImageState};
use crate::ui::popup::{PopupAccent, popup_help, popup_help_line};

pub(super) fn draw(frame: &mut Frame, app: &App) {
    let Some(url) = app.image_viewer_url().map(str::to_owned) else {
        return;
    };

    let area = app.content_area(frame.area());
    frame.render_widget(Clear, area);
    let accent = PopupAccent::Info.color();
    let help = popup_help(&[("Esc", "close")]);
    let block = Block::default()
        .title(Line::from(Span::styled(
            " Image ",
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        )))
        .title_bottom(popup_help_line(&help).centered())
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .style(Style::default().bg(crate::ui::theme::palette().image_viewer_bg));
    let image_area = block.inner(area);
    frame.render_widget(block, area);
    if image_area.is_empty() {
        return;
    }

    app.request_image_fetch(&url);
    let Some(picker) = app.image_picker_ref() else {
        draw_message(frame, image_area, "Image display is unavailable");
        return;
    };

    let mut cache = app.image_cache().borrow_mut();
    let Some(state) = cache.get_mut(&url) else {
        let msg = format!("{} Loading image…", app.spinner_frame());
        draw_message(frame, image_area, &msg);
        return;
    };
    match state {
        ImageState::Loaded(image) if picker.protocol_type() == ProtocolType::Kitty => {
            let font_size = picker.font_size();
            let mut zoom_picker = ratatui_image::picker::Picker::from_fontsize((
                (font_size.0 / 2).max(1),
                (font_size.1 / 2).max(1),
            ));
            zoom_picker.set_protocol_type(ProtocolType::Kitty);
            if image.render(
                frame,
                &zoom_picker,
                image_area,
                image_area.height,
                0,
                !app.image_already_rendered(&url),
            ) {
                app.mark_image_rendered(&url);
            }
        }
        ImageState::Loaded(image) => {
            let protocol = image.protocol_mut(picker);
            let background = protocol.background_color();
            protocol.resize_encode_render(
                &Resize::Scale(None),
                background,
                image_area,
                frame.buffer_mut(),
            );
            app.mark_image_rendered(&url);
        }
        ImageState::Loading { .. } => {
            let msg = format!("{} Loading image…", app.spinner_frame());
            draw_message(frame, image_area, &msg);
        }
        ImageState::Failed { .. } => draw_message(frame, image_area, "Could not load image"),
        ImageState::Video => draw_message(frame, image_area, "This media is a video"),
    }
}

fn draw_message(frame: &mut Frame, area: Rect, message: &str) {
    let row = area.y + area.height / 2;
    let target = Rect::new(area.x, row, area.width, 1);
    frame.render_widget(
        Paragraph::new(Span::styled(message, crate::ui::theme::muted()))
            .alignment(Alignment::Center),
        target,
    );
}
