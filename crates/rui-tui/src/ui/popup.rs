//! Shared popup chrome: sizing, borders, help footers, and list selection styles.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Padding},
};

pub(crate) struct FilterPopupOption {
    pub(crate) label: String,
    pub(crate) color: Color,
    pub(crate) active: bool,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_filter_popup(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    width: u16,
    options: &[FilterPopupOption],
    selected: usize,
    multiple: bool,
    current_scroll: usize,
) -> (usize, usize) {
    let help = if multiple {
        popup_help(&[
            ("j/k", "move"),
            ("Space", "toggle"),
            ("Enter", "apply"),
            ("Esc", "cancel"),
        ])
    } else {
        popup_help(&[("j/k", "move"), ("Enter", "apply"), ("Esc", "cancel")])
    };

    draw_filter_popup_with_help(
        frame,
        area,
        title,
        width,
        options,
        selected,
        current_scroll,
        &help,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_filter_popup_with_help(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    width: u16,
    options: &[FilterPopupOption],
    selected: usize,
    current_scroll: usize,
    help: &str,
) -> (usize, usize) {
    use unicode_width::UnicodeWidthStr;

    let content_width = options
        .iter()
        .map(|option| option.label.width() as u16 + 8)
        .max()
        .unwrap_or(0);
    let popup_width = width
        .max(help.width() as u16 + 2)
        .max(title.width() as u16 + 2)
        .max(content_width)
        .min(area.width.saturating_sub(4));
    let (popup_area, inner) = render_popup_shell_with_area(
        frame,
        area,
        popup_width,
        options.len() as u16 + 2,
        title,
        help,
        PopupAccent::Info,
    );
    let offset = selection_scroll_offset(
        current_scroll,
        selected,
        options.len(),
        inner.height as usize,
    );
    let items = options
        .iter()
        .enumerate()
        .skip(offset)
        .take(inner.height as usize)
        .map(|(index, option)| {
            let is_selected = index == selected;
            let marker = selection_marker(is_selected);
            let check = super::icons::filter_check_slot(option.active);
            let label_style = Style::default()
                .fg(option.color)
                .add_modifier(if is_selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                });
            let marker_style = if is_selected {
                Style::default()
                    .fg(crate::ui::theme::cyan())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let check_style = if option.active {
                Style::default()
                    .fg(crate::ui::theme::green())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let item = ListItem::new(Line::from(vec![
                Span::styled(marker, marker_style),
                Span::styled(check, check_style),
                Span::styled(option.label.clone(), label_style),
            ]));
            if is_selected {
                item.style(Style::default().bg(crate::ui::theme::selected_row_bg()))
            } else {
                item
            }
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), inner);
    super::scrollbar::render_border_scrollbar(
        frame,
        popup_area,
        options.len(),
        inner.height as usize,
        offset,
        true,
    );
    (offset, inner.height as usize)
}

pub(crate) fn selection_scroll_offset(
    current: usize,
    selected: usize,
    count: usize,
    visible: usize,
) -> usize {
    if visible == 0 || count <= visible {
        return 0;
    }
    let max_offset = count - visible;
    let current = current.min(max_offset);
    if selected < current {
        selected
    } else if selected >= current.saturating_add(visible) {
        selected.saturating_add(1).saturating_sub(visible)
    } else {
        current
    }
    .min(max_offset)
}

/// Visual role of a popup. Border and selection colors follow this accent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupAccent {
    /// Browse / info lists (CI, activity, comments, commits, filters, help).
    Info,
    /// Editable / confirm actions (submit, comment, search, confirms).
    Action,
    /// Merge / auto-merge flow.
    Merge,
    /// Error dialogs.
    Error,
    /// Success flash messages.
    Success,
}

impl PopupAccent {
    pub fn color(self) -> Color {
        match self {
            Self::Info => crate::ui::theme::cyan(),
            Self::Action => crate::ui::theme::yellow(),
            Self::Merge => crate::ui::theme::magenta(),
            Self::Error => crate::ui::theme::red(),
            Self::Success => crate::ui::theme::green(),
        }
    }
}

/// Standard large overlay: ~80% × 70% of the terminal.
pub fn large_popup_size(area: Rect) -> (u16, u16) {
    let w = (area.width * 80 / 100)
        .max(50)
        .min(area.width.saturating_sub(4));
    let h = (area.height * 70 / 100)
        .max(10)
        .min(area.height.saturating_sub(4));
    (w, h)
}

/// Width a text input gets inside a large overlay, i.e. the width its content
/// wraps at. The key handlers need the same number as the renderer, so both ask
/// this instead of each subtracting the border and horizontal padding themselves.
pub fn large_popup_inner_width(area: Rect) -> usize {
    large_popup_size(area).0.saturating_sub(4) as usize
}

/// Taller overlay for dense content (e.g. review summary): ~80% × 80%.
pub fn tall_popup_size(area: Rect) -> (u16, u16) {
    let w = (area.width * 80 / 100)
        .max(50)
        .min(area.width.saturating_sub(4));
    let h = (area.height * 80 / 100)
        .max(10)
        .min(area.height.saturating_sub(4));
    (w, h)
}

/// Help / documentation overlay: ~76% × 82%.
pub fn help_popup_size(area: Rect) -> (u16, u16) {
    let w = (area.width * 76 / 100)
        .max(56)
        .min(area.width.saturating_sub(4));
    let h = (area.height * 82 / 100)
        .max(20)
        .min(area.height.saturating_sub(2));
    (w, h)
}

pub fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width.saturating_sub(width)) / 2,
        area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    )
}

/// Footer help line: `" key action │ key action "`.
pub fn popup_help(parts: &[(&str, &str)]) -> String {
    let joined = parts
        .iter()
        .map(|(key, action)| format!("{key} {action}"))
        .collect::<Vec<_>>()
        .join(" \u{2502} ");
    format!(" {joined} ")
}

/// Style a `popup_help` string with bold white keys and muted descriptions so
/// modal footers match the main footer bar rhythm.
pub fn popup_help_line(help: &str) -> Line<'static> {
    let trimmed = help.trim();
    if trimmed.is_empty() {
        return Line::default();
    }
    let key_style = Style::default()
        .fg(super::theme::white())
        .add_modifier(Modifier::BOLD);
    let desc_style = super::theme::muted();
    let sep_style = super::theme::separator();

    let mut spans = vec![Span::raw(" ")];
    for (index, segment) in trimmed.split(" \u{2502} ").enumerate() {
        if index > 0 {
            spans.push(Span::styled(" \u{2502} ", sep_style));
        }
        if let Some((key, desc)) = segment.split_once(' ') {
            spans.push(Span::styled(key.to_string(), key_style));
            spans.push(Span::styled(format!(" {desc}"), desc_style));
        } else {
            spans.push(Span::styled(segment.to_string(), desc_style));
        }
    }
    spans.push(Span::raw(" "));
    Line::from(spans)
}

/// Gently dim the underlying screen cells outside `exclude` so centered modal
/// popups have crisp figure-ground separation.
pub(crate) fn dim_backdrop(frame: &mut Frame, backdrop_area: Rect, exclude: Rect) {
    let buf = frame.buffer_mut();
    let area = backdrop_area.intersection(*buf.area());
    let (tr, tg, tb) = super::theme::palette().backdrop_target;
    let dim_rgb = |color: Color| match color {
        Color::Rgb(r, g, b) => Some(Color::Rgb(
            ((u16::from(r) * 48 + u16::from(tr) * 52) / 100) as u8,
            ((u16::from(g) * 48 + u16::from(tg) * 52) / 100) as u8,
            ((u16::from(b) * 48 + u16::from(tb) * 52) / 100) as u8,
        )),
        _ => None,
    };
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if x >= exclude.x && x < exclude.right() && y >= exclude.y && y < exclude.bottom() {
                continue;
            }
            if let Some(cell) = buf.cell_mut((x, y)) {
                if let Some(fg) = dim_rgb(cell.fg) {
                    cell.set_fg(fg);
                } else {
                    cell.modifier.insert(Modifier::DIM);
                }
                if let Some(bg) = dim_rgb(cell.bg) {
                    cell.set_bg(bg);
                }
            }
        }
    }
}

pub fn popup_block(title: impl Into<String>, help: &str, accent: PopupAccent) -> Block<'static> {
    let title_str = title.into();
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent.color()))
        .padding(Padding::horizontal(1));
    if !title_str.is_empty() {
        block = block.title(Line::from(Span::styled(
            title_str,
            Style::default()
                .fg(accent.color())
                .add_modifier(Modifier::BOLD),
        )));
    }
    if !help.is_empty() {
        block = block.title_bottom(popup_help_line(help).centered());
    }
    block
}

/// Clear a centered area, draw the bordered shell, return the inner content rect.
pub fn render_popup_shell(
    frame: &mut Frame,
    area: Rect,
    width: u16,
    height: u16,
    title: impl Into<String>,
    help: &str,
    accent: PopupAccent,
) -> Rect {
    render_popup_shell_with_area(frame, area, width, height, title, help, accent).1
}

/// Like [`render_popup_shell`], but also returns the outer popup rect (for overlays).
pub fn render_popup_shell_with_area(
    frame: &mut Frame,
    area: Rect,
    width: u16,
    height: u16,
    title: impl Into<String>,
    help: &str,
    accent: PopupAccent,
) -> (Rect, Rect) {
    let popup_area = centered_rect(area, width, height);
    dim_backdrop(frame, area, popup_area);
    let inner = render_popup_block(frame, popup_area, popup_block(title, help, accent));
    (popup_area, inner)
}

pub fn render_popup_block(frame: &mut Frame, area: Rect, block: Block<'_>) -> Rect {
    frame.render_widget(Clear, area);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

/// Single-line input text with a block caret at `cursor` (a char index).
/// `None` draws the text without a caret. Past the end the caret is an
/// inverted space, matching the multi-line comment editor.
pub fn input_spans(text: &str, cursor: Option<usize>) -> Vec<Span<'static>> {
    let text_style = super::theme::input_text();
    let Some(cursor) = cursor else {
        return vec![Span::styled(text.to_string(), text_style)];
    };
    let byte_cursor = text
        .char_indices()
        .nth(cursor)
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    let (before, after) = text.split_at(byte_cursor);
    let mut spans = Vec::new();
    if !before.is_empty() {
        spans.push(Span::styled(before.to_string(), text_style));
    }
    let caret_style = super::theme::input_caret();
    match after.chars().next() {
        Some(character) => {
            spans.push(Span::styled(character.to_string(), caret_style));
            let rest = &after[character.len_utf8()..];
            if !rest.is_empty() {
                spans.push(Span::styled(rest.to_string(), text_style));
            }
        }
        None => spans.push(Span::styled(" ", caret_style)),
    }
    spans
}

/// The `/ ` prefix shared by every search prompt.
pub fn search_prompt_span() -> Span<'static> {
    Span::styled("/ ", Style::default().fg(super::theme::yellow()))
}

pub fn selection_marker(selected: bool) -> &'static str {
    if selected {
        super::icons::selection_marker()
    } else {
        super::theme::SELECTION_MARKER_BLANK
    }
}

pub fn selected_style(accent: PopupAccent) -> Style {
    super::theme::emphasis(accent.color())
}

pub fn normal_style() -> Style {
    super::theme::body()
}

pub fn dim_style() -> Style {
    super::theme::muted()
}

/// Focus highlight for option chips inside action popups.
pub fn focused_chip_style(accent: PopupAccent) -> Style {
    Style::default()
        .fg(super::theme::on_accent_fg())
        .bg(accent.color())
        .add_modifier(Modifier::BOLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_help_joins_with_pipes() {
        assert_eq!(
            popup_help(&[("j/k", "nav"), ("Enter", "open"), ("Esc", "close")]),
            " j/k nav \u{2502} Enter open \u{2502} Esc close "
        );
    }

    #[test]
    fn popup_help_single_part() {
        assert_eq!(popup_help(&[("Esc", "close")]), " Esc close ");
    }

    #[test]
    fn accent_colors_are_stable() {
        assert_eq!(PopupAccent::Info.color(), crate::ui::theme::cyan());
        assert_eq!(PopupAccent::Action.color(), crate::ui::theme::yellow());
        assert_eq!(PopupAccent::Merge.color(), crate::ui::theme::magenta());
        assert_eq!(PopupAccent::Error.color(), crate::ui::theme::red());
        assert_eq!(PopupAccent::Success.color(), crate::ui::theme::green());
    }

    #[test]
    fn selection_scrolls_only_when_it_reaches_a_viewport_edge() {
        assert_eq!(selection_scroll_offset(0, 4, 20, 5), 0);
        assert_eq!(selection_scroll_offset(0, 5, 20, 5), 1);
        assert_eq!(selection_scroll_offset(10, 10, 20, 5), 10);
        assert_eq!(selection_scroll_offset(10, 9, 20, 5), 9);
        assert_eq!(selection_scroll_offset(10, 14, 20, 5), 10);
        assert_eq!(selection_scroll_offset(10, 15, 20, 5), 11);
    }

    #[test]
    fn centered_rect_centers_within_area() {
        let area = Rect::new(0, 0, 100, 40);
        let popup = centered_rect(area, 50, 20);
        assert_eq!(popup, Rect::new(25, 10, 50, 20));
    }

    #[test]
    fn large_popup_size_clamps_to_area() {
        let tiny = Rect::new(0, 0, 20, 8);
        let (w, h) = large_popup_size(tiny);
        assert!(w <= 16);
        assert!(h <= 4);
    }

    #[test]
    fn selection_marker_uses_triangle() {
        assert_eq!(selection_marker(true), "\u{25B6} ");
        assert_eq!(selection_marker(false), "  ");
    }

    #[test]
    fn popup_help_line_bolds_keys_and_dims_descriptions() {
        let line = popup_help_line(&popup_help(&[("j/k", "move"), ("Esc", "close")]));
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, " j/k move │ Esc close ");
        let jk = line.spans.iter().find(|s| s.content == "j/k").unwrap();
        assert_eq!(jk.style.fg, Some(super::super::theme::white()));
        assert!(jk.style.add_modifier.contains(Modifier::BOLD));
        let desc = line.spans.iter().find(|s| s.content == " move").unwrap();
        assert_eq!(desc.style.fg, Some(super::super::theme::text_muted()));
    }

    #[test]
    fn dim_backdrop_attenuates_cells_outside_popup_only() {
        use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};

        let mut terminal = Terminal::new(TestBackend::new(20, 6)).unwrap();
        let full = Rect::new(0, 0, 20, 6);
        let popup = Rect::new(4, 1, 12, 4);
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new("background text")
                        .style(Style::default().fg(Color::Rgb(200, 200, 200))),
                    full,
                );
                dim_backdrop(frame, full, popup);
            })
            .unwrap();

        let outside = terminal.backend().buffer().cell((0, 0)).unwrap().fg;
        assert_eq!(outside, Color::Rgb(96, 96, 96));

        super::super::theme::with_mode(super::super::theme::ThemeMode::Light, || {
            let mut light_terminal = Terminal::new(TestBackend::new(20, 6)).unwrap();
            light_terminal
                .draw(|frame| {
                    frame.render_widget(
                        Paragraph::new("background text")
                            .style(Style::default().fg(Color::Rgb(30, 30, 40))),
                        full,
                    );
                    dim_backdrop(frame, full, popup);
                })
                .unwrap();
            let Color::Rgb(r, g, b) = light_terminal.backend().buffer().cell((0, 0)).unwrap().fg
            else {
                panic!("expected rgb foreground");
            };
            // In light mode, dark ink washes lighter toward the light canvas.
            assert!(r > 120 && g > 120 && b > 120, "{r},{g},{b}");
            assert_eq!(
                focused_chip_style(PopupAccent::Info).fg,
                Some(Color::Rgb(255, 255, 255))
            );
        });
    }
}
