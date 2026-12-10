use ratatui::{
    Frame,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::app::App;
use crate::app::agent_messages::AgentMessage;
use crate::task_log::format_clock;

use super::popup::{PopupAccent, popup_help, render_popup_shell_with_area};
use super::theme;
use super::wrap_to_width;

pub(crate) fn draw(frame: &mut Frame, app: &App) {
    if !app.agent_messages_open() {
        return;
    }
    let area = app.content_area(frame.area());
    let width = ((area.width as u32 * 8 / 10) as u16)
        .max(24)
        .min(area.width);
    let height = ((area.height as u32 * 6 / 10) as u16)
        .max(6)
        .min(area.height);
    let help = popup_help(&[("j/k", "scroll"), ("g", "newest"), ("q/Esc", "close")]);
    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        width,
        height,
        " Agent messages ",
        &help,
        PopupAccent::Info,
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let total = app.agent_messages().len();
    let scroll = app.agent_messages_scroll();
    let lines = message_lines(app.agent_messages(), scroll, inner.width as usize);
    frame.render_widget(Paragraph::new(lines), inner);
    super::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        total,
        inner.height as usize,
        scroll,
        true,
    );
}

fn message_lines(messages: &[AgentMessage], skip: usize, width: usize) -> Vec<Line<'static>> {
    if messages.is_empty() {
        return vec![Line::from(Span::styled(
            "No messages from the repo Agent yet",
            theme::muted(),
        ))];
    }
    let width = width.max(1);
    let style = Style::default().fg(theme::white());
    messages
        .iter()
        .rev()
        .skip(skip)
        .flat_map(|message| {
            let prefix = format!("{}  ", format_clock(message.at));
            let indent = " ".repeat(prefix.len());
            let mut rows = Vec::new();
            let mut lines = message.text.split('\n');
            let first = lines.next().unwrap_or("");
            for chunk in wrap_to_width(&format!("{prefix}{first}"), width) {
                rows.push(Line::from(Span::styled(chunk, style)));
            }
            for line in lines {
                if line.is_empty() {
                    rows.push(Line::from(""));
                } else {
                    for chunk in wrap_to_width(&format!("{indent}{line}"), width) {
                        rows.push(Line::from(Span::styled(chunk, style)));
                    }
                }
            }
            rows
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(text: &str) -> AgentMessage {
        AgentMessage {
            at: std::time::SystemTime::UNIX_EPOCH,
            text: text.into(),
        }
    }

    fn texts(lines: &[Line<'_>]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    #[test]
    fn message_lines_show_the_newest_first_from_the_scroll_offset() {
        let messages = [message("first"), message("second"), message("third")];

        let rows = texts(&message_lines(&messages, 1, 80));

        assert_eq!(rows.len(), 2);
        assert!(rows[0].ends_with("  second"));
        assert!(rows[1].ends_with("  first"));
    }

    #[test]
    fn message_lines_say_so_when_nothing_arrived() {
        let rows = texts(&message_lines(&[], 0, 80));
        assert_eq!(
            rows,
            vec!["No messages from the repo Agent yet".to_string()]
        );
    }

    #[test]
    fn message_lines_render_multiline_messages_with_indent() {
        let messages = [message("line one\nline two\n\nline four")];

        let rows = texts(&message_lines(&messages, 0, 80));

        assert_eq!(rows.len(), 4);
        assert!(rows[0].ends_with("  line one"), "{:?}", rows);
        assert_eq!(rows[1], "          line two");
        assert_eq!(rows[2], "");
        assert_eq!(rows[3], "          line four");
    }
}
