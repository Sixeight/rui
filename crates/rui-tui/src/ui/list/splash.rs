use super::*;

pub(super) const SPLASH_LOCKUP_MIN_ROWS: u16 = 10;
pub(super) const SPLASH_LOCKUP_MIN_COLS: u16 = 34;
pub(super) const SPLASH_MASCOT_MIN_ROWS: u16 = 8;
pub(super) const SPLASH_MASCOT_MIN_COLS: u16 = 16;
pub(super) const SPLASH_LOCKUP_GAP: &str = "   ";
pub(super) const SPLASH_LOCKUP_WIDTH: usize = 11 + SPLASH_LOCKUP_GAP.len() + 17;

pub(super) fn startup_splash_lines(
    tick: usize,
    repository: &str,
    spinner: &str,
    rows: u16,
    cols: u16,
) -> Vec<Line<'static>> {
    let show_lockup = rows >= SPLASH_LOCKUP_MIN_ROWS && cols >= SPLASH_LOCKUP_MIN_COLS;
    let show_mascot =
        !show_lockup && rows >= SPLASH_MASCOT_MIN_ROWS && cols >= SPLASH_MASCOT_MIN_COLS;
    let mut lines = Vec::new();

    if show_lockup {
        lines.extend(splash_lockup_lines(tick));
        lines.push(splash_wordmark_underline(tick));
        lines.push(Line::raw(""));
    } else if show_mascot {
        lines.extend(super::mascot_lines_mood(tick, super::MascotMood::Happy));
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "rui",
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        )));
    } else if rows >= 3 {
        lines.push(Line::from(Span::styled(
            "rui",
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        )));
        if rows >= 4 {
            lines.push(Line::raw(""));
        }
    }
    if rows >= 2 {
        lines.push(Line::from(Span::styled(
            repository.to_string(),
            Style::default().fg(crate::ui::theme::text_body()),
        )));
    }
    lines.push(Line::from(vec![
        Span::styled(
            spinner.to_string(),
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            " fetching pull requests",
            Style::default().fg(crate::ui::theme::text_muted()),
        ),
    ]));
    lines
}

pub(crate) fn draw_startup_splash_content(
    frame: &mut Frame,
    area: Rect,
    tick: usize,
    repository: &str,
    spinner: &str,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let lines = startup_splash_lines(tick, repository, spinner, area.height, area.width);
    let text_height = lines.len() as u16;
    let pad = area.height.saturating_sub(text_height) / 2;
    let content = Rect::new(
        area.x,
        area.y + pad,
        area.width,
        area.height.saturating_sub(pad),
    );
    frame.render_widget(
        Paragraph::new(Text::from(lines)).alignment(Alignment::Center),
        content,
    );
}

pub(super) fn draw_startup_splash(frame: &mut Frame, app: &App, area: Rect) {
    draw_startup_splash_content(
        frame,
        area,
        app.tick_count(),
        &app.repository_label(),
        app.spinner_frame(),
    );
}

pub(super) fn splash_wordmark_lines() -> Vec<Line<'static>> {
    // Lowercase "rui" in half-block pixels (17x8 -> 17x4 cells) matching the top bar brand.
    // 0 = transparent, 1 = cyan ink, 2 = yellow accent dot on 'i'.
    const ART: &[&[u8]] = &[
        &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2],
        &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        &[1, 1, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        &[1, 1, 1, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        &[1, 1, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        &[1, 1, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
        &[1, 1, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0, 1, 1],
    ];
    let palette = [
        None,
        Some(crate::ui::theme::cyan()),
        Some(crate::ui::theme::yellow()),
    ];
    super::render_half_block_rows(ART, &palette)
}

pub(super) fn splash_lockup_lines(tick: usize) -> Vec<Line<'static>> {
    let mascot = super::mascot_lines_mood(tick, super::MascotMood::Happy);
    let wordmark = splash_wordmark_lines();
    mascot
        .into_iter()
        .zip(wordmark)
        .map(|(left, right)| {
            let mut spans = left.spans;
            spans.push(Span::raw(SPLASH_LOCKUP_GAP));
            spans.extend(right.spans);
            Line::from(spans)
        })
        .collect()
}

pub(super) fn splash_wordmark_underline(tick: usize) -> Line<'static> {
    let span = SPLASH_LOCKUP_WIDTH - 1;
    let cycle = span * 2;
    let step = (tick / 2) % cycle;
    let head = if step <= span { step } else { cycle - step };
    let cyan = Style::default().fg(crate::ui::theme::cyan());
    let base = Style::default().fg(crate::ui::theme::border());
    let spans = (0..SPLASH_LOCKUP_WIDTH)
        .map(|col| match col.abs_diff(head) {
            0..=1 => Span::styled("━", cyan),
            2 => Span::styled("─", cyan),
            _ => Span::styled("─", base),
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}
