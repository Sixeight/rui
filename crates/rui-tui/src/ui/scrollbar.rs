//! Border-embedded scrollbars, diff overview rulers, and horizontal scroll cues.
//!
//! Draws directly onto a panel's existing rounded border so scroll affordances
//! consume zero content columns.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};

use super::theme;

/// Priority-ordered mark shown on the diff panel's right-border overview ruler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OverviewMark {
    Added,
    Removed,
    Comment,
    CiError,
}

impl OverviewMark {
    fn color(self) -> Color {
        match self {
            Self::Added => theme::green(),
            Self::Removed | Self::CiError => theme::red(),
            Self::Comment => theme::yellow(),
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Self::Added | Self::Removed => "│",
            Self::Comment | Self::CiError => "┃",
        }
    }
}

/// Computes `(thumb_start, thumb_len)` within `0..track_len`, or `None` when
/// everything already fits in the viewport.
pub(crate) fn thumb_bounds(
    total: usize,
    visible: usize,
    offset: usize,
    track_len: usize,
) -> Option<(usize, usize)> {
    if track_len < 2 || visible == 0 || total <= visible {
        return None;
    }
    let thumb_len = ((visible.saturating_mul(track_len)) / total).clamp(1, track_len);
    let max_offset = total - visible;
    let clamped_offset = offset.min(max_offset);
    let max_start = track_len - thumb_len;
    let thumb_start = (clamped_offset.saturating_mul(max_start) + max_offset / 2)
        .checked_div(max_offset)
        .unwrap_or(0)
        .min(max_start);
    Some((thumb_start, thumb_len))
}

/// Draw a 1-cell scrollbar thumb directly on the right border of `border_area`.
pub(crate) fn render_border_scrollbar(
    frame: &mut Frame,
    border_area: Rect,
    total: usize,
    visible: usize,
    offset: usize,
    focused: bool,
) {
    render_diff_overview_scrollbar(frame, border_area, total, visible, offset, focused, &[]);
}

/// Draw a right-border scrollbar with optional diff/comment overview ticks.
pub(crate) fn render_diff_overview_scrollbar(
    frame: &mut Frame,
    border_area: Rect,
    total: usize,
    visible: usize,
    offset: usize,
    focused: bool,
    markers: &[(usize, OverviewMark)],
) {
    if border_area.width < 2 || border_area.height < 4 {
        return;
    }
    let track_len = usize::from(border_area.height - 2);
    let Some((thumb_start, thumb_len)) = thumb_bounds(total, visible, offset, track_len) else {
        return;
    };

    let buf = frame.buffer_mut();
    let x = border_area.right().saturating_sub(1);
    let track_top = border_area.y + 1;
    if x >= buf.area().right() {
        return;
    }

    // Aggregate highest-priority overview mark per track cell.
    let mut cell_marks: Vec<Option<OverviewMark>> = vec![None; track_len];
    if !markers.is_empty() && total > 0 {
        for &(row, mark) in markers {
            if row >= total {
                continue;
            }
            let cell_idx = (row.saturating_mul(track_len) / total).min(track_len - 1);
            if cell_marks[cell_idx].is_none_or(|existing| mark > existing) {
                cell_marks[cell_idx] = Some(mark);
            }
        }
    }

    let thumb_fg = if focused {
        theme::border_focused()
    } else {
        theme::text_muted()
    };

    for (idx, mark) in cell_marks.into_iter().enumerate() {
        let y = track_top + idx as u16;
        if y >= buf.area().bottom() {
            break;
        }
        let in_thumb = idx >= thumb_start && idx < thumb_start + thumb_len;
        if let Some(cell) = buf.cell_mut((x, y)) {
            if in_thumb {
                cell.set_symbol("┃")
                    .set_style(Style::default().fg(thumb_fg).add_modifier(if focused {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }));
            } else if let Some(mark) = mark {
                cell.set_symbol(mark.symbol())
                    .set_style(Style::default().fg(mark.color()));
            }
        }
    }
}

/// Draw subtle `◀`/`▶` horizontal-scroll indicators on the bottom-right edge of
/// `border_area` whenever the content overflows horizontally.
pub(crate) fn render_horizontal_scroll_indicators(
    frame: &mut Frame,
    border_area: Rect,
    h_scroll: usize,
    has_right_overflow: bool,
) {
    let show_left = h_scroll > 0;
    let show_right = has_right_overflow;
    if (!show_left && !show_right) || border_area.width < 10 || border_area.height < 2 {
        return;
    }

    let y = border_area.bottom().saturating_sub(1);
    let buf = frame.buffer_mut();
    if y >= buf.area().bottom() {
        return;
    }

    let text: Vec<(&str, Style)> = match (show_left, show_right) {
        (true, true) => vec![
            (" ", Style::default()),
            (
                "◀",
                Style::default()
                    .fg(theme::cyan())
                    .add_modifier(Modifier::BOLD),
            ),
            (" ", Style::default()),
            (
                "▶",
                Style::default()
                    .fg(theme::cyan())
                    .add_modifier(Modifier::BOLD),
            ),
            (" ", Style::default()),
        ],
        (true, false) => vec![
            (" ", Style::default()),
            (
                "◀",
                Style::default()
                    .fg(theme::cyan())
                    .add_modifier(Modifier::BOLD),
            ),
            (" ", Style::default()),
        ],
        (false, true) => vec![
            (" ", Style::default()),
            ("▶", Style::default().fg(theme::text_muted())),
            (" ", Style::default()),
        ],
        (false, false) => return,
    };

    let width = text.len() as u16;
    let start_x = border_area.right().saturating_sub(width + 2);
    if start_x <= border_area.x {
        return;
    }
    for (i, (sym, style)) in text.into_iter().enumerate() {
        let x = start_x + i as u16;
        if x < buf.area().right()
            && let Some(cell) = buf.cell_mut((x, y))
        {
            cell.set_symbol(sym).set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        Terminal,
        backend::TestBackend,
        widgets::{Block, BorderType, Borders},
    };

    #[test]
    fn thumb_bounds_returns_none_when_content_fits() {
        assert_eq!(thumb_bounds(10, 10, 0, 8), None);
        assert_eq!(thumb_bounds(5, 10, 0, 8), None);
        assert_eq!(thumb_bounds(20, 10, 0, 1), None);
    }

    #[test]
    fn thumb_bounds_tracks_top_middle_and_bottom() {
        assert_eq!(thumb_bounds(100, 20, 0, 10), Some((0, 2)));
        assert_eq!(thumb_bounds(100, 20, 40, 10), Some((4, 2)));
        assert_eq!(thumb_bounds(100, 20, 80, 10), Some((8, 2)));
    }

    #[test]
    fn border_scrollbar_draws_thumb_and_overview_markers_on_right_border() {
        let mut terminal = Terminal::new(TestBackend::new(20, 10)).unwrap();
        let area = Rect::new(0, 0, 20, 10);
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded),
                    area,
                );
                render_diff_overview_scrollbar(
                    frame,
                    area,
                    80,
                    20,
                    0,
                    true,
                    &[(60, OverviewMark::Comment), (75, OverviewMark::Removed)],
                );
            })
            .unwrap();

        let buf = terminal.backend().buffer();
        // Top of right border track has the focused thumb.
        assert_eq!(buf.cell((19, 1)).unwrap().symbol(), "┃");
        assert_eq!(buf.cell((19, 1)).unwrap().fg, theme::border_focused());
        // Comment mark lower on the border renders in yellow.
        assert_eq!(buf.cell((19, 7)).unwrap().symbol(), "┃");
        assert_eq!(buf.cell((19, 7)).unwrap().fg, theme::yellow());
        // Removed mark near the bottom renders in red.
        assert_eq!(buf.cell((19, 8)).unwrap().symbol(), "│");
        assert_eq!(buf.cell((19, 8)).unwrap().fg, theme::red());
    }

    #[test]
    fn horizontal_scroll_indicators_draw_on_bottom_border() {
        let mut terminal = Terminal::new(TestBackend::new(20, 6)).unwrap();
        let area = Rect::new(0, 0, 20, 6);
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded),
                    area,
                );
                render_horizontal_scroll_indicators(frame, area, 4, true);
            })
            .unwrap();

        let bottom: String = (0..20)
            .map(|x| terminal.backend().buffer().cell((x, 5)).unwrap().symbol())
            .collect();
        assert!(bottom.contains("◀ ▶"), "bottom border: {bottom:?}");
    }
}
