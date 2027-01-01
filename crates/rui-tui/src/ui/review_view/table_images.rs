use super::conversation::image_slot_rows_for_state;
use crate::app::{App, ImageState};
use mat::{ContentBlock, Table, TableLayout};

pub(super) fn layout_table(table: &Table, width: usize, app: &App) -> TableLayout {
    layout_table_in_viewport(table, width, app, None)
}

fn prewrap_table_cells(table: &Table, width: usize) -> Table {
    let width = width.max(1);
    let columns = table
        .rows
        .iter()
        .map(|row| row.iter().map(|c| c.colspan.clamp(1, 64)).sum::<usize>())
        .max()
        .unwrap_or(1)
        .max(1);
    let narrow = width < columns.saturating_mul(2).saturating_add(1);
    let widths: Vec<usize> = if narrow {
        Vec::new()
    } else {
        let space = width - columns - 1;
        (0..columns)
            .map(|col| space / columns + usize::from(col < space % columns))
            .collect()
    };

    let rows = table
        .rows
        .iter()
        .map(|row| {
            let mut column = 0usize;
            row.iter()
                .map(|cell| {
                    let span = cell
                        .colspan
                        .clamp(1, 64)
                        .min(columns.saturating_sub(column).max(1));
                    let cell_width = if narrow {
                        width
                    } else {
                        widths[column..column + span].iter().sum::<usize>() + span - 1
                    };
                    column = (column + span).min(columns);
                    let content = cell
                        .content
                        .iter()
                        .flat_map(|block| match block {
                            ContentBlock::Text(line) => {
                                crate::markdown::wrap_line(line.clone(), cell_width)
                                    .into_iter()
                                    .map(ContentBlock::Text)
                                    .collect()
                            }
                            other => vec![other.clone()],
                        })
                        .collect();
                    mat::TableCell {
                        colspan: cell.colspan,
                        content,
                    }
                })
                .collect()
        })
        .collect();
    Table { rows }
}

pub(super) fn layout_table_in_viewport(
    table: &Table,
    width: usize,
    app: &App,
    viewport: Option<(usize, usize, usize)>,
) -> TableLayout {
    let wrapped_table = prewrap_table_cells(table, width);
    let mut layout = wrapped_table.layout(width, |url, cell_width| {
        let mut cache = app.image_cache().borrow_mut();
        let state = cache.get_mut(url)?;
        if !matches!(state, ImageState::Loaded(_)) {
            return None;
        }
        app.protect_image_for_frame(url);
        Some(image_slot_rows_for_state(
            Some(state),
            cell_width.min(u16::MAX as usize) as u16,
            app.image_picker_ref(),
        ))
    });
    let row_starts: Vec<usize> = layout
        .lines
        .iter()
        .enumerate()
        .filter_map(|(idx, line)| {
            line.spans
                .first()
                .is_some_and(|span| span.content.starts_with(['┌', '├']))
                .then_some(idx)
        })
        .collect();
    let total_lines = layout.lines.len();
    for (row_idx, row) in table.rows.iter().enumerate() {
        let near_viewport = match viewport {
            Some((table_start, viewport_top, viewport_bottom)) => {
                let (row_start, row_end) = if row_starts.len() == table.rows.len() {
                    let start = row_starts[row_idx];
                    let end = row_starts.get(row_idx + 1).copied().unwrap_or(total_lines);
                    (start, end)
                } else {
                    (0, total_lines)
                };
                table_start.saturating_add(row_end) >= viewport_top
                    && table_start.saturating_add(row_start) <= viewport_bottom
            }
            None => true,
        };
        for cell in row {
            for block in &cell.content {
                if let ContentBlock::Image { url, .. } = block {
                    app.request_image_fetch_for_viewport(url, near_viewport);
                }
            }
        }
    }
    let border_fg = crate::ui::theme::table_border_fg();
    for line in &mut layout.lines {
        for span in &mut line.spans {
            if span.style.fg == Some(mat::TABLE_BORDER_FG) {
                span.style = span.style.fg(border_fg);
            }
        }
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use mat::{ContentBlock, RenderOptions, Renderer};

    #[test]
    fn loaded_table_images_share_a_row_and_stay_inside_the_columns() {
        let app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        for url in ["before.png", "after.png"] {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(420, 640)),
            ));
        }
        let blocks = Renderer::default().render_blocks(r#"<table><tr><th>Before</th><th>After</th></tr><tr><td><img src="before.png"></td><td><img src="after.png"></td></tr></table>"#, &RenderOptions::default());
        let ContentBlock::Table(table) = &blocks[0] else {
            panic!("expected table")
        };
        for width in [41, 80, 160] {
            let layout = layout_table(table, width, &app);
            assert_eq!(layout.images.len(), 2);
            let [left, right] = layout.images.as_slice() else {
                unreachable!()
            };
            assert_eq!(left.row, right.row);
            assert!(left.column + left.width < right.column);
            assert!(right.column + right.width < width);
            assert!(left.row + left.height < layout.lines.len());
            assert!(right.row + right.height < layout.lines.len());
        }
    }

    #[test]
    fn side_by_side_kitty_table_images_stop_transmitting_once_settled() {
        use ratatui::{Terminal, backend::TestBackend, layout::Rect};
        use ratatui_image::picker::{Picker, ProtocolType};
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);
        app.set_image_picker(picker);
        for url in ["before.png", "after.png"] {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(420, 640)),
            ));
        }
        let blocks = Renderer::default().render_blocks(
            "| Before | After |\n| --- | --- |\n| ![Before](before.png) | ![After](after.png) |",
            &RenderOptions::default(),
        );
        let table = blocks
            .iter()
            .find_map(|block| match block {
                ContentBlock::Table(table) => Some(table),
                _ => None,
            })
            .expect("table block");
        let mut terminal = Terminal::new(TestBackend::new(33, 40)).unwrap();
        for _ in 0..40 {
            let layout = layout_table(table, 33, &app);
            terminal
                .draw(|frame| {
                    super::super::conversation::render_image_overlays(
                        frame,
                        &app,
                        &layout.images,
                        Rect::new(0, 0, 33, 40),
                        0,
                    )
                })
                .unwrap();
        }
        let mut cache = app.image_cache().borrow_mut();
        for url in ["before.png", "after.png"] {
            let Some(ImageState::Loaded(loaded)) = cache.get_mut(url) else {
                unreachable!()
            };
            assert_eq!(
                loaded.kitty_send_state().map(|(sends_left, _)| sends_left),
                Some(0),
                "{url} keeps transmitting"
            );
        }
    }

    #[test]
    fn markdown_table_images_share_a_row_and_stay_inside_the_columns() {
        let app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        for url in ["before.png", "after.png"] {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(420, 640)),
            ));
        }
        let blocks = Renderer::default().render_blocks(
            "| 修正前 | 修正後 |\n| --- | --- |\n| ![修正前](before.png) | ![修正後](after.png) |",
            &RenderOptions::default(),
        );
        let table = blocks
            .iter()
            .find_map(|block| match block {
                ContentBlock::Table(table) => Some(table),
                _ => None,
            })
            .expect("table block");
        let layout = layout_table(table, 80, &app);
        let [left, right] = layout.images.as_slice() else {
            panic!("expected two table images")
        };
        assert_eq!(left.row, right.row);
        assert!(left.column + left.width < right.column);
        assert!(right.column + right.width < 80);
    }

    #[test]
    fn large_badge_table_keeps_all_images_loaded_and_settled() {
        use ratatui::{Terminal, backend::TestBackend, layout::Rect};
        use ratatui_image::picker::{Picker, ProtocolType};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);
        app.set_image_picker(picker);

        let mut markdown = String::from("| Package | Age | Confidence |\n| --- | --- | --- |\n");
        let mut urls = Vec::new();
        for idx in 0..20 {
            let age =
                format!("https://developer.mend.io/api/mc/badges/age/pypi/pkg-{idx}/1.0?slim=true");
            let conf = format!(
                "https://developer.mend.io/api/mc/badges/confidence/pypi/pkg-{idx}/1.0/1.1?slim=true"
            );
            markdown.push_str(&format!(
                "| pkg-{idx} | ![age]({age}) | ![confidence]({conf}) |\n"
            ));
            urls.push(age);
            urls.push(conf);
        }

        for url in &urls {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(80, 20)),
            ));
        }

        let blocks = Renderer::default().render_blocks(&markdown, &RenderOptions::default());
        let table = blocks
            .iter()
            .find_map(|block| match block {
                ContentBlock::Table(table) => Some(table),
                _ => None,
            })
            .expect("table block");

        let mut terminal = Terminal::new(TestBackend::new(100, 60)).unwrap();
        for _ in 0..40 {
            let layout = layout_table(table, 100, &app);
            assert_eq!(
                layout.images.len(),
                urls.len(),
                "all 40 badges must stay laid out as images without falling back to URL text"
            );
            terminal
                .draw(|frame| {
                    super::super::conversation::render_image_overlays(
                        frame,
                        &app,
                        &layout.images,
                        Rect::new(0, 0, 100, 60),
                        0,
                    )
                })
                .unwrap();
        }

        let mut cache = app.image_cache().borrow_mut();
        for url in &urls {
            let Some(ImageState::Loaded(loaded)) = cache.get_mut(url) else {
                panic!("{url} was evicted from image_cache");
            };
            assert_eq!(
                loaded.kitty_send_state().map(|(sends_left, _)| sends_left),
                Some(0),
                "{url} keeps retransmitting instead of settling"
            );
        }
    }

    #[test]
    fn table_layout_does_not_evict_loaded_images_while_requesting_unloaded_ones() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        #[allow(deprecated)]
        let mut picker = ratatui_image::picker::Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
        app.set_image_picker(picker);

        let mut markdown = String::from("| Package | Age | Confidence |\n| --- | --- | --- |\n");
        let mut urls = Vec::new();
        for idx in 0..20 {
            let age = format!("https://example.com/age-{idx}.png");
            let conf = format!("https://example.com/conf-{idx}.png");
            markdown.push_str(&format!(
                "| pkg-{idx} | ![age]({age}) | ![confidence]({conf}) |\n"
            ));
            urls.push(age);
            urls.push(conf);
        }

        for url in &urls[..10] {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(80, 20)),
            ));
        }

        let blocks = Renderer::default().render_blocks(&markdown, &RenderOptions::default());
        let table = blocks
            .iter()
            .find_map(|block| match block {
                ContentBlock::Table(table) => Some(table),
                _ => None,
            })
            .expect("table block");

        let layout = layout_table(table, 100, &app);
        assert_eq!(layout.images.len(), 10);

        let cache = app.image_cache().borrow();
        for url in &urls[..10] {
            assert!(
                matches!(cache.peek(url), Some(ImageState::Loaded(_))),
                "{url} was evicted before render_image_overlays could draw it"
            );
        }
    }

    #[test]
    fn viewport_table_layout_fetches_visible_rows_and_skips_offscreen_when_at_budget() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        #[allow(deprecated)]
        let mut picker = ratatui_image::picker::Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
        app.set_image_picker(picker);

        // Fill cache to its byte budget so offscreen fetches are gated.
        app.image_cache().borrow_mut().set_limits_for_test(400, 64);
        app.image_cache().borrow_mut().insert(
            "https://example.com/budget-filler.png".to_string(),
            ImageState::Loaded(Box::new(crate::app::LoadedImage::new(
                image::DynamicImage::new_rgba8(10, 10),
            ))),
        );
        assert!(app.image_cache().borrow().is_at_budget());

        let mut markdown = String::from("| Package | Badge |\n| --- | --- |\n");
        for idx in 0..30 {
            markdown.push_str(&format!(
                "| pkg-{idx} | ![badge](https://example.com/row-{idx}.png) |\n"
            ));
        }
        let blocks = Renderer::default().render_blocks(&markdown, &RenderOptions::default());
        let table = blocks
            .iter()
            .find_map(|block| match block {
                ContentBlock::Table(table) => Some(table),
                _ => None,
            })
            .expect("table block");

        let _ = layout_table_in_viewport(table, 80, &app, Some((0, 0, 10)));

        let cache = app.image_cache().borrow();
        assert!(
            matches!(
                cache.peek("https://example.com/row-0.png"),
                Some(ImageState::Loading { .. })
            ),
            "visible top row should be queued for fetch even at budget"
        );
        assert!(
            cache.peek("https://example.com/row-29.png").is_none(),
            "far offscreen row should not be queued when cache is at budget"
        );
    }

    #[test]
    fn layout_table_preserves_callout_border_and_list_hanging_indent_inside_cells() {
        let app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let cell_lines = crate::markdown::markdown_to_lines(
            "- long bullet item inside a table cell that wraps",
            ratatui::style::Color::White,
            None,
            None,
        );
        let table = Table {
            rows: vec![vec![
                mat::TableCell {
                    colspan: 1,
                    content: vec![ContentBlock::Text(ratatui::text::Line::from("Col"))],
                },
                mat::TableCell {
                    colspan: 1,
                    content: cell_lines.into_iter().map(ContentBlock::Text).collect(),
                },
            ]],
        };
        let layout = layout_table(&table, 40, &app);
        let row_texts: Vec<String> = layout
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
        let bullet_row = row_texts
            .iter()
            .position(|text| text.contains("• long bullet"))
            .unwrap_or_else(|| panic!("missing bullet row: {row_texts:?}"));
        let cont_row = &row_texts[bullet_row + 1];
        let bullet_col_start = cont_row
            .match_indices('│')
            .nth(1)
            .map(|(idx, ch)| idx + ch.len())
            .expect("second column border");
        let after_border = &cont_row[bullet_col_start..];
        assert!(
            after_border.starts_with("    "),
            "expected hanging indent inside table cell, got: {row_texts:?}"
        );
    }
}
