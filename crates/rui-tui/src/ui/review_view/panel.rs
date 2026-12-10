use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Style,
    text::Line,
    widgets::{Block, BorderType, Borders, Paragraph},
};

pub(super) struct ReviewPanel<'a> {
    pub title: Option<Line<'a>>,
    pub footer: Option<Line<'a>>,
    pub border_style: Style,
    pub header: Option<(Line<'a>, Style)>,
    pub subheader: Option<(Line<'a>, Style)>,
    pub search: Option<Line<'a>>,
}

pub(super) struct PanelAreas {
    pub inner: Rect,
    pub content: Rect,
}

impl ReviewPanel<'_> {
    pub fn render(self, frame: &mut Frame, area: Rect) -> PanelAreas {
        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(self.border_style);
        if let Some(title) = self.title {
            block = block.title(title);
        }
        if let Some(footer) = self.footer {
            block = block.title_bottom(footer);
        }
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let mut content = inner;
        for row in [
            self.header,
            self.subheader,
            self.search.map(|line| (line, Style::default())),
        ]
        .into_iter()
        .flatten()
        {
            let chunks =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(content);
            frame.render_widget(Paragraph::new(row.0).style(row.1), chunks[0]);
            content = chunks[1];
        }
        PanelAreas { inner, content }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, style::Color};

    #[test]
    fn panel_renders_border_header_and_search_in_order() {
        let mut terminal = Terminal::new(TestBackend::new(24, 9)).unwrap();
        let mut areas = None;
        terminal
            .draw(|frame| {
                areas = Some(
                    ReviewPanel {
                        title: Some(Line::from(" Diff ")),
                        footer: Some(Line::from(" help ")),
                        border_style: Style::default().fg(Color::Cyan),
                        header: Some((Line::from("file.rs"), Style::default().bg(Color::Blue))),
                        subheader: Some((
                            Line::from("uses: core.rs"),
                            Style::default().bg(Color::DarkGray),
                        )),
                        search: Some(Line::from("/query")),
                    }
                    .render(frame, Rect::new(2, 1, 20, 7)),
                );
            })
            .unwrap();
        let areas = areas.unwrap();
        assert_eq!(areas.inner, Rect::new(3, 2, 18, 5));
        assert_eq!(areas.content, Rect::new(3, 5, 18, 2));
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer.cell((3, 2)).unwrap().symbol(), "f");
        assert_eq!(buffer.cell((3, 3)).unwrap().symbol(), "u");
        assert_eq!(buffer.cell((3, 4)).unwrap().symbol(), "/");
        assert_eq!(buffer.cell((2, 1)).unwrap().fg, Color::Cyan);
        assert_eq!(buffer.cell((3, 2)).unwrap().bg, Color::Blue);
        assert_eq!(buffer.cell((3, 3)).unwrap().bg, Color::DarkGray);
    }

    #[test]
    fn panel_without_optional_rows_preserves_full_inner_area() {
        let mut terminal = Terminal::new(TestBackend::new(12, 5)).unwrap();
        let mut areas = None;
        terminal
            .draw(|frame| {
                areas = Some(
                    ReviewPanel {
                        title: None,
                        footer: None,
                        border_style: Style::default(),
                        header: None,
                        subheader: None,
                        search: None,
                    }
                    .render(frame, Rect::new(0, 0, 12, 5)),
                );
            })
            .unwrap();
        assert_eq!(areas.unwrap().content, Rect::new(1, 1, 10, 3));
    }
}
