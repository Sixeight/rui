use anyhow::Result;
use libghostty_vt::{
    RenderState, Terminal,
    render::{CellIterator, Colors, Dirty, RowIteration, RowIterator},
    screen::{Cell as GhosttyCell, CellContentTag, CellWide},
    style::{Id as StyleId, RgbColor, Style as GhosttyStyle, StyleColor, Underline},
};
use ratatui::{
    buffer::{Buffer, Cell as RatatuiCell},
    layout::Rect,
    style::{Color, Modifier},
};

pub(super) const NARROW_AGENT_PANEL_WIDTH: u16 = 80;

const ASCII_BYTES: [u8; 128] = {
    let mut bytes = [0u8; 128];
    let mut i = 0;
    while i < 128 {
        bytes[i] = i as u8;
        i += 1;
    }
    bytes
};

#[inline]
fn ascii_str(cp: u32) -> &'static str {
    let idx = cp as usize;
    // SAFETY: ASCII_BYTES[idx..idx + 1] contains a single byte in 0..128, which is valid UTF-8.
    unsafe { std::str::from_utf8_unchecked(&ASCII_BYTES[idx..idx + 1]) }
}

#[inline]
fn rgb(color: RgbColor) -> Color {
    Color::Rgb(color.r, color.g, color.b)
}

#[derive(Clone, Copy)]
struct ResolvedStyle {
    fg: Color,
    bg: Color,
    modifier: Modifier,
}

#[inline]
fn resolve_style(
    style: GhosttyStyle,
    colors: &Colors,
    default_fg: Color,
    default_bg: Color,
) -> ResolvedStyle {
    let mut modifier = Modifier::empty();
    if style.bold {
        modifier |= Modifier::BOLD;
    }
    if style.faint {
        modifier |= Modifier::DIM;
    }
    if style.italic {
        modifier |= Modifier::ITALIC;
    }
    if style.inverse {
        modifier |= Modifier::REVERSED;
    }
    if style.invisible {
        modifier |= Modifier::HIDDEN;
    }
    if style.strikethrough {
        modifier |= Modifier::CROSSED_OUT;
    }
    if style.blink {
        modifier |= Modifier::SLOW_BLINK;
    }
    if style.underline != Underline::None {
        modifier |= Modifier::UNDERLINED;
    }
    let fg = match style.fg_color {
        StyleColor::None => default_fg,
        StyleColor::Palette(index) => rgb(colors.palette[usize::from(index.0)]),
        StyleColor::Rgb(color) => rgb(color),
    };
    let bg = match style.bg_color {
        StyleColor::None => default_bg,
        StyleColor::Palette(index) => rgb(colors.palette[usize::from(index.0)]),
        StyleColor::Rgb(color) => rgb(color),
    };
    ResolvedStyle { fg, bg, modifier }
}

#[inline]
fn write_empty_cell(target: &mut RatatuiCell, style: ResolvedStyle) {
    if target.symbol() != " " {
        target.set_symbol(" ");
    }
    target.fg = style.fg;
    target.bg = style.bg;
    target.modifier = style.modifier;
    target.set_diff_option(ratatui::buffer::CellDiffOption::None);
}

#[inline]
fn write_codepoint(target: &mut RatatuiCell, cp: u32) {
    if cp == 0 {
        if target.symbol() != " " {
            target.set_symbol(" ");
        }
    } else if cp < 128 {
        let sym = ascii_str(cp);
        if target.symbol() != sym {
            target.set_symbol(sym);
        }
    } else if let Some(ch) = char::from_u32(cp) {
        let mut utf8 = [0u8; 4];
        target.set_symbol(ch.encode_utf8(&mut utf8));
    } else if target.symbol() != " " {
        target.set_symbol(" ");
    }
}

pub(super) fn is_narrow_agent_area(area: Rect) -> bool {
    area.width < NARROW_AGENT_PANEL_WIDTH
}

pub(super) fn panel_area(area: Rect) -> Rect {
    let width = ((u32::from(area.width) * 2 / 5) as u16)
        .max(1)
        .min(area.width);
    Rect::new(area.right() - width, area.y, width, area.height)
}

pub(super) fn effective_panel_area(area: Rect, fullscreen: bool) -> Rect {
    if fullscreen || is_narrow_agent_area(area) {
        area
    } else {
        panel_area(area)
    }
}

/// Split an agent panel area into `(block_area, footer_area)` so the panel's
/// bottom border and 1-line key-hint footer align with the main `rui` views.
pub(super) fn panel_layout(area: Rect) -> (Rect, Rect) {
    if area.width == 0 || area.height < 2 {
        (area, Rect::default())
    } else {
        let block_area = Rect::new(area.x, area.y, area.width, area.height - 1);
        let footer_area = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        (block_area, footer_area)
    }
}

pub(super) fn inner_area(area: Rect) -> Rect {
    let (block_area, _) = panel_layout(area);
    block_area.inner(ratatui::layout::Margin::new(1, 1))
}

#[inline]
fn terminal_default_bg(terminal: &Terminal<'_, '_>) -> Color {
    // Inherit the outer terminal's canvas (and transparency) unless the child
    // explicitly overrode the background via OSC 11.
    match (terminal.bg_color(), terminal.default_bg_color()) {
        (Ok(Some(effective)), Ok(default)) if Some(effective) != default => rgb(effective),
        _ => Color::Reset,
    }
}

pub(super) struct TerminalRenderer {
    state: RenderState<'static>,
    rows: RowIterator<'static>,
    cells: CellIterator<'static>,
    buffer: Buffer,
    colors: Option<Colors>,
    default_bg: Option<Color>,
    symbol: String,
    empty_cell: Option<GhosttyCell>,
    row_styles: Vec<(StyleId, ResolvedStyle)>,
}

impl TerminalRenderer {
    pub(super) fn new() -> Result<Self> {
        Ok(Self {
            state: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            buffer: Buffer::empty(Rect::default()),
            colors: None,
            default_bg: None,
            symbol: String::new(),
            empty_cell: None,
            row_styles: Vec::with_capacity(16),
        })
    }

    pub(super) fn render(
        &mut self,
        terminal: &Terminal<'static, '_>,
        area: Rect,
        buffer: &mut Buffer,
    ) -> Result<Option<(u16, u16)>> {
        if area.width == 0 || area.height == 0 {
            return Ok(None);
        }
        let viewport = Rect::new(0, 0, area.width, area.height);
        let resized = self.buffer.area != viewport;
        if resized {
            self.buffer = Buffer::empty(viewport);
        }
        let snapshot = self.state.update(terminal)?;
        let dirty = snapshot.dirty()?;
        let default_bg = terminal_default_bg(terminal);
        if resized
            || dirty != Dirty::Clean
            || self.colors.is_none()
            || self.default_bg != Some(default_bg)
        {
            let colors = snapshot.colors()?;
            let full = resized
                || dirty == Dirty::Full
                || self.colors.as_ref() != Some(&colors)
                || self.default_bg != Some(default_bg);
            let default_style = ResolvedStyle {
                fg: rgb(colors.foreground),
                bg: default_bg,
                modifier: Modifier::empty(),
            };
            let width = usize::from(area.width);
            let mut rows = self.rows.update(&snapshot)?;
            if full {
                let mut y = 0u16;
                while let Some(row) = rows.next() {
                    if y >= area.height {
                        break;
                    }
                    decode_row(
                        row,
                        &mut self.cells,
                        &colors,
                        default_style,
                        &mut self.empty_cell,
                        &mut self.row_styles,
                        &mut self.symbol,
                        &mut self.buffer.content
                            [usize::from(y) * width..(usize::from(y) + 1) * width],
                    )?;
                    y += 1;
                }
                for rem_y in y..area.height {
                    let row_start = usize::from(rem_y) * width;
                    for cell in &mut self.buffer.content[row_start..row_start + width] {
                        write_empty_cell(cell, default_style);
                    }
                }
            } else {
                while let Some((y, row)) = rows.next_dirty() {
                    if y >= area.height {
                        break;
                    }
                    decode_row(
                        row,
                        &mut self.cells,
                        &colors,
                        default_style,
                        &mut self.empty_cell,
                        &mut self.row_styles,
                        &mut self.symbol,
                        &mut self.buffer.content
                            [usize::from(y) * width..(usize::from(y) + 1) * width],
                    )?;
                }
            }
            snapshot.clean()?;
            self.colors = Some(colors);
            self.default_bg = Some(default_bg);
        }

        let width = usize::from(area.width);
        let src = &self.buffer.content;
        for y in 0..area.height {
            let src_start = usize::from(y) * width;
            let dst_start = buffer.index_of(area.x, area.y + y);
            let src_row = &src[src_start..src_start + width];
            let dst_row = &mut buffer.content[dst_start..dst_start + width];
            for (dst_cell, src_cell) in dst_row.iter_mut().zip(src_row) {
                dst_cell.clone_from(src_cell);
            }
        }

        let cursor = snapshot.cursor()?;
        if cursor.visible
            && let Some(cursor) = cursor.viewport
            && cursor.x < area.width
            && cursor.y < area.height
        {
            return Ok(Some((area.x + cursor.x, area.y + cursor.y)));
        }
        Ok(None)
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_row(
    row: &RowIteration<'static, '_>,
    cells: &mut CellIterator<'static>,
    colors: &Colors,
    default_style: ResolvedStyle,
    empty_cell: &mut Option<GhosttyCell>,
    row_styles: &mut Vec<(StyleId, ResolvedStyle)>,
    symbol: &mut String,
    row_slice: &mut [RatatuiCell],
) -> Result<()> {
    let raw_row = row.raw_row()?;
    let row_is_styled = raw_row.is_styled()?;
    let row_has_graphemes = raw_row.has_grapheme_cluster()?;
    let raw_cells = row.cells_raw()?;
    row_styles.clear();

    let mut cell_iter = if row_is_styled || row_has_graphemes {
        Some(cells.update(row)?)
    } else {
        None
    };
    let mut prev_simple: Option<(GhosttyCell, usize)> = None;
    let mut rendered_cols = 0usize;

    for (x, raw_cell) in raw_cells.take(row_slice.len()).enumerate() {
        rendered_cols = x + 1;
        if *empty_cell == Some(raw_cell) {
            write_empty_cell(&mut row_slice[x], default_style);
            continue;
        }
        if let Some((prev_raw, prev_x)) = prev_simple
            && raw_cell == prev_raw
        {
            let (left, right) = row_slice.split_at_mut(x);
            right[0].clone_from(&left[prev_x]);
            continue;
        }

        let content_tag = raw_cell.content_tag()?;
        let wide = raw_cell.wide()?;
        let has_styling = row_is_styled && raw_cell.has_styling()?;

        if !has_styling && content_tag == CellContentTag::Codepoint && wide == CellWide::Narrow {
            let cp = raw_cell.codepoint()?;
            if cp == 0 {
                *empty_cell = Some(raw_cell);
                write_empty_cell(&mut row_slice[x], default_style);
            } else {
                let target = &mut row_slice[x];
                target.fg = default_style.fg;
                target.bg = default_style.bg;
                target.modifier = Modifier::empty();
                target.set_diff_option(ratatui::buffer::CellDiffOption::None);
                write_codepoint(target, cp);
                prev_simple = Some((raw_cell, x));
            }
            continue;
        }

        let mut resolved = if has_styling {
            let style_id = raw_cell.style_id()?;
            if let Some(&(_, cached)) = row_styles.iter().find(|&&(id, _)| id == style_id) {
                cached
            } else {
                let iter = cell_iter
                    .as_mut()
                    .expect("cell_iter is initialized whenever row_is_styled is true");
                iter.select(x as u16)?;
                let resolved =
                    resolve_style(iter.style()?, colors, default_style.fg, default_style.bg);
                row_styles.push((style_id, resolved));
                resolved
            }
        } else {
            default_style
        };

        match content_tag {
            CellContentTag::BgColorPalette => {
                resolved.bg = rgb(colors.palette[usize::from(raw_cell.bg_color_palette()?.0)]);
            }
            CellContentTag::BgColorRgb => {
                resolved.bg = rgb(raw_cell.bg_color_rgb()?);
            }
            CellContentTag::Codepoint | CellContentTag::CodepointGrapheme => {}
        }

        let target = &mut row_slice[x];
        target.fg = resolved.fg;
        target.bg = resolved.bg;
        target.modifier = resolved.modifier;

        match wide {
            CellWide::SpacerTail => {
                if target.symbol() != " " {
                    target.set_symbol(" ");
                }
                target.set_diff_option(ratatui::buffer::CellDiffOption::Skip);
            }
            CellWide::SpacerHead => {
                if target.symbol() != " " {
                    target.set_symbol(" ");
                }
                target.set_diff_option(ratatui::buffer::CellDiffOption::None);
            }
            CellWide::Narrow | CellWide::Wide => {
                target.set_diff_option(ratatui::buffer::CellDiffOption::None);
                match content_tag {
                    CellContentTag::Codepoint => {
                        write_codepoint(target, raw_cell.codepoint()?);
                    }
                    CellContentTag::CodepointGrapheme => {
                        let iter = cell_iter
                            .as_mut()
                            .expect("cell_iter is initialized whenever row_has_graphemes is true");
                        iter.select(x as u16)?;
                        iter.graphemes_utf8(symbol)?;
                        if symbol.is_empty() {
                            if target.symbol() != " " {
                                target.set_symbol(" ");
                            }
                        } else {
                            target.set_symbol(symbol);
                        }
                    }
                    CellContentTag::BgColorPalette | CellContentTag::BgColorRgb => {
                        if target.symbol() != " " {
                            target.set_symbol(" ");
                        }
                    }
                }
            }
        }

        if content_tag == CellContentTag::CodepointGrapheme {
            prev_simple = None;
        } else {
            prev_simple = Some((raw_cell, x));
        }
    }

    for cell in &mut row_slice[rendered_cols..] {
        write_empty_cell(cell, default_style);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_renderer_restores_cached_rows_and_updates_text_cursor_and_geometry() {
        let mut terminal = Terminal::new(12, 4).unwrap();
        let mut renderer = TerminalRenderer::new().unwrap();
        let area = Rect::new(3, 2, 12, 4);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 12));
        terminal.vt_write("日e\u{301}\r\nsecond".as_bytes());
        renderer.render(&terminal, area, &mut buffer).unwrap();
        let expected = buffer.clone();
        buffer.reset();
        renderer.render(&terminal, area, &mut buffer).unwrap();
        assert_eq!(buffer, expected);
        terminal.vt_write(b"\x1b[2;1H\x1b[2Kchanged\x1b[?25l");
        assert_eq!(renderer.render(&terminal, area, &mut buffer).unwrap(), None);
        assert_eq!(buffer[(3, 2)].symbol(), "日");
        assert_eq!(buffer[(5, 2)].symbol(), "e\u{301}");
        assert_eq!(buffer[(3, 3)].symbol(), "c");
        let moved = Rect::new(5, 1, 12, 4);
        renderer.render(&terminal, moved, &mut buffer).unwrap();
        assert_eq!(buffer[(5, 1)].symbol(), "日");
        terminal.resize(8, 3, 0, 0).unwrap();
        terminal.vt_write(b"\x1b[2J\x1b[Hresize\x1b[?25h");
        let resized = Rect::new(5, 1, 8, 3);
        assert_eq!(
            renderer.render(&terminal, resized, &mut buffer).unwrap(),
            Some((11, 1))
        );
        assert_eq!(buffer[(5, 1)].symbol(), "r");
        assert_ne!(
            buffer[(6, 1)].diff_option,
            ratatui::buffer::CellDiffOption::Skip
        );
    }

    #[test]
    fn terminal_renderer_updates_colors_and_scrollback() {
        let mut terminal = Terminal::new(12, 3).unwrap();
        let mut renderer = TerminalRenderer::new().unwrap();
        let area = Rect::new(0, 0, 12, 3);
        let mut buffer = Buffer::empty(area);
        terminal.vt_write(b"first\r\nsecond\r\nthird\r\nfourth");
        renderer.render(&terminal, area, &mut buffer).unwrap();
        terminal.scroll_viewport(libghostty_vt::terminal::ScrollViewport::Top);
        renderer.render(&terminal, area, &mut buffer).unwrap();
        assert_eq!(buffer[(0, 0)].symbol(), "f");
        terminal.scroll_viewport(libghostty_vt::terminal::ScrollViewport::Bottom);
        terminal.vt_write(b"\x1b[H\x1b[31mred\x1b[0m plain");
        renderer.render(&terminal, area, &mut buffer).unwrap();
        let mut fresh = TerminalRenderer::new().unwrap();
        let mut expected = Buffer::empty(area);
        fresh.render(&terminal, area, &mut expected).unwrap();
        assert_eq!(buffer, expected);
        assert_ne!(buffer[(0, 0)].fg, buffer[(4, 0)].fg);
    }

    fn reference_render(terminal: &Terminal<'static, '_>, area: Rect, buffer: &mut Buffer) {
        let mut state = RenderState::new().unwrap();
        let mut rows = RowIterator::new().unwrap();
        let mut cells = CellIterator::new().unwrap();
        let snapshot = state.update(terminal).unwrap();
        let colors = snapshot.colors().unwrap();
        let default_bg = terminal_default_bg(terminal);
        let default_style = ratatui::style::Style::default()
            .fg(rgb(colors.foreground))
            .bg(default_bg);
        let mut row_iter = rows.update(&snapshot).unwrap();
        let mut symbol = String::new();
        let mut y = 0;
        while let Some(row) = row_iter.next() {
            if y >= area.height {
                break;
            }
            for x in 0..area.width {
                buffer[(area.x + x, area.y + y)].reset();
                buffer[(area.x + x, area.y + y)].set_style(default_style);
            }
            let mut cell_iter = cells.update(row).unwrap();
            let mut x = 0;
            while let Some(cell) = cell_iter.next() {
                if x >= area.width {
                    break;
                }
                let style = cell.style().unwrap();
                let mut modifiers = Modifier::empty();
                for (enabled, modifier) in [
                    (style.bold, Modifier::BOLD),
                    (style.faint, Modifier::DIM),
                    (style.italic, Modifier::ITALIC),
                    (style.inverse, Modifier::REVERSED),
                    (style.invisible, Modifier::HIDDEN),
                    (style.strikethrough, Modifier::CROSSED_OUT),
                    (style.blink, Modifier::SLOW_BLINK),
                    (style.underline != Underline::None, Modifier::UNDERLINED),
                ] {
                    if enabled {
                        modifiers |= modifier;
                    }
                }
                let target = &mut buffer[(area.x + x, area.y + y)];
                target.set_style(
                    ratatui::style::Style::default()
                        .fg(rgb(cell.fg_color().unwrap().unwrap_or(colors.foreground)))
                        .bg(cell.bg_color().unwrap().map_or(default_bg, rgb))
                        .add_modifier(modifiers),
                );
                match cell.raw_cell().unwrap().wide().unwrap() {
                    CellWide::SpacerTail => {
                        target.set_diff_option(ratatui::buffer::CellDiffOption::Skip);
                    }
                    CellWide::SpacerHead => {}
                    _ => {
                        cell.graphemes_utf8(&mut symbol).unwrap();
                        if !symbol.is_empty() {
                            target.set_symbol(&symbol);
                        }
                    }
                }
                x += 1;
            }
            y += 1;
        }
    }

    #[test]
    fn fast_terminal_renderer_matches_reference_across_styles_graphemes_colors_and_scroll() {
        let mut terminal = Terminal::new(24, 6).unwrap();
        let mut renderer = TerminalRenderer::new().unwrap();
        let area = Rect::new(2, 1, 24, 6);
        let mut actual = Buffer::empty(Rect::new(0, 0, 30, 10));
        let mut expected = Buffer::empty(Rect::new(0, 0, 30, 10));

        // Plain ASCII, repeated chars, palette/RGB fg+bg, modifiers, wide CJK, combining marks, bg-only cells.
        terminal.vt_write(
            concat!(
                "plain ---- \x1b[1;3;4;31;44mboldred\x1b[0m\r\n",
                "\x1b[38;2;12;34;56;48;2;200;150;100mrgb\x1b[7;9;2;5;8minv\x1b[0m   \r\n",
                "日本語 e\u{301} 👨‍👩‍👧 ok\r\n",
                "\x1b[48;5;196m      \x1b[48;2;10;20;30m    \x1b[0m\r\n",
                "line5\r\nline6\r\nline7"
            )
            .as_bytes(),
        );

        renderer.render(&terminal, area, &mut actual).unwrap();
        reference_render(&terminal, area, &mut expected);
        assert_eq!(actual, expected);

        // Partial update on one line + clean frame re-blit.
        terminal.vt_write(b"\x1b[2;1H\x1b[32mupdated\x1b[0m");
        renderer.render(&terminal, area, &mut actual).unwrap();
        reference_render(&terminal, area, &mut expected);
        assert_eq!(actual, expected);

        actual.reset();
        renderer.render(&terminal, area, &mut actual).unwrap();
        assert_eq!(actual, expected);

        // OSC color change (background + palette entry) must invalidate cached colors.
        terminal.vt_write(b"\x1b]11;#102030\x07\x1b]4;1;#ff5500\x07");
        renderer.render(&terminal, area, &mut actual).unwrap();
        reference_render(&terminal, area, &mut expected);
        assert_eq!(actual, expected);

        // Scrollback top and back to bottom.
        terminal.scroll_viewport(libghostty_vt::terminal::ScrollViewport::Top);
        renderer.render(&terminal, area, &mut actual).unwrap();
        reference_render(&terminal, area, &mut expected);
        assert_eq!(actual, expected);
    }

    #[test]
    #[ignore = "terminal rendering performance measurement"]
    fn terminal_rendering_reuses_unchanged_cells() {
        let mut terminal = Terminal::new(120, 50).unwrap();
        terminal.vt_write(b"hello \x1b[31mworld\x1b[0m");
        let area = Rect::new(0, 0, 120, 50);
        let mut buffer = Buffer::empty(area);
        let mut renderer = TerminalRenderer::new().unwrap();
        renderer.render(&terminal, area, &mut buffer).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..100 {
            renderer.render(&terminal, area, &mut buffer).unwrap();
        }
        let unchanged = start.elapsed();
        let mut frame_bytes = Vec::new();
        frame_bytes.extend_from_slice(b"\x1b[H");
        for row in 0..50 {
            frame_bytes.extend_from_slice(
                format!(
                    "\x1b[38;5;{}mrow {:02}: \x1b[1mfn\x1b[0m \x1b[32mrender\x1b[0m(x: usize) -> usize {{ x + {} }}\r\n",
                    (row % 6) + 1,
                    row,
                    row
                )
                .as_bytes(),
            );
        }
        let start = std::time::Instant::now();
        for _ in 0..100 {
            terminal.vt_write(&frame_bytes);
            renderer.render(&terminal, area, &mut buffer).unwrap();
        }
        let changed = start.elapsed();
        eprintln!("100 frames at 120x50: unchanged={unchanged:?}, changed={changed:?}");
        assert!(
            unchanged * 4 < changed,
            "Unchanged cells are being decoded on every frame"
        );
    }

    #[test]
    fn terminal_panel_occupies_right_two_fifths_at_full_height() {
        assert_eq!(
            panel_area(Rect::new(3, 2, 100, 24)),
            Rect::new(63, 2, 40, 24)
        );
        assert_eq!(panel_area(Rect::new(0, 0, 1, 1)), Rect::new(0, 0, 1, 1));
        assert_eq!(panel_area(Rect::default()), Rect::default());
    }

    #[test]
    fn effective_panel_area_uses_full_area_on_narrow_terminals() {
        assert_eq!(
            effective_panel_area(Rect::new(0, 0, 79, 24), false),
            Rect::new(0, 0, 79, 24)
        );
        assert_eq!(
            effective_panel_area(Rect::new(0, 0, 80, 24), false),
            Rect::new(48, 0, 32, 24)
        );
        assert_eq!(
            effective_panel_area(Rect::new(0, 0, 100, 24), true),
            Rect::new(0, 0, 100, 24)
        );
    }

    #[test]
    fn default_background_uses_terminal_reset_until_osc_11_override() {
        let mut terminal = Terminal::new(12, 3).unwrap();
        terminal
            .set_default_bg_color(Some(RgbColor {
                r: 0xff,
                g: 0xff,
                b: 0xff,
            }))
            .unwrap();
        terminal.vt_write(b"plain \x1b[48;2;10;20;30mbg\x1b[0m");
        let mut renderer = TerminalRenderer::new().unwrap();
        let area = Rect::new(0, 0, 12, 3);
        let mut buffer = Buffer::empty(area);
        renderer.render(&terminal, area, &mut buffer).unwrap();

        assert_eq!(buffer[(0, 0)].bg, Color::Reset);
        assert_eq!(buffer[(6, 0)].bg, Color::Rgb(10, 20, 30));

        // Explicit OSC 11 background override from the child must still paint.
        terminal.vt_write(b"\x1b]11;#102030\x07");
        renderer.render(&terminal, area, &mut buffer).unwrap();
        assert_eq!(buffer[(0, 0)].bg, Color::Rgb(0x10, 0x20, 0x30));

        // OSC 111 resets back to the outer terminal canvas.
        terminal.vt_write(b"\x1b]111\x07");
        renderer.render(&terminal, area, &mut buffer).unwrap();
        assert_eq!(buffer[(0, 0)].bg, Color::Reset);
    }
}
