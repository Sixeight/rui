mod markdown_content;
mod overview;
mod render;

use markdown_content::{
    ConversationMarkdownWidth, conversation_markdown_blocks, conversation_markdown_content_width,
    description_markdown_width, description_source_lines,
    markdown_block_starts_before_viewport_end, markdown_may_exceed_line_estimate,
    should_render_markdown_block,
};
use overview::*;
pub(super) use render::draw_conversation;

use super::helpers::{card_header, truncate_str, wrap_line};
use super::markdown::{ContentBlock, IMAGE_HEIGHT, VIDEO_HEIGHT, is_rendered_table_line};
use super::syntax::{
    bg_added, bg_card_header, bg_context, bg_hunk_header, bg_removed, cursor_bg, fg_code_quote_bar,
    fg_comment_bar, fg_comment_body, fg_comment_border, fg_comment_header, fg_line_number,
    fg_markdown_body, find_syntax, highlight_code_snippet_lines, highlight_content,
    highlight_context,
};
use super::{helpers, markdown, panel, table_images};

use crate::types::{CheckRunPresentation as _, PullRequestPresentation as _};
use mat::ImagePlacement;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{List, ListItem, Paragraph},
};
use ratatui_image::{
    Resize,
    picker::{Picker, ProtocolType},
};

use std::collections::HashMap;

use crate::app::{App, ImageState};
use crate::types::{DiffFocus, ReactionTarget, Screen, TimelineEntry, format_datetime};

use super::syntax::review_border;

/// A `ListItem` that keeps its text readable, so diff search can match the
/// rows the conversation panel actually shows.
pub(super) struct ConversationRow<'a> {
    pub(super) content: Text<'a>,
    pub(super) style: Style,
}

impl<'a> ConversationRow<'a> {
    pub(super) fn new(content: impl Into<Text<'a>>) -> Self {
        Self {
            content: content.into(),
            style: Style::default(),
        }
    }

    pub(super) fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub(super) fn plain_text(&self) -> String {
        self.content
            .lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect()
    }

    pub(super) fn into_list_item(self) -> ListItem<'a> {
        ListItem::new(self.content).style(self.style)
    }
}

pub(super) fn format_reactions(reactions: &HashMap<String, u64>) -> Option<Line<'static>> {
    super::helpers::reaction_summary_spans(reactions).map(Line::from)
}

/// Rows the conversation list reserves for an image.
///
/// A loading image stays compact until its dimensions are known. Once loaded,
/// `image_slot_rows_for_state` reserves the fitted height for the actual image.
pub(super) fn image_slot_rows(state: Option<&ImageState>) -> usize {
    match state {
        Some(ImageState::Loaded(_)) => IMAGE_HEIGHT as usize,
        _ => 1,
    }
}

fn terminal_is_tmux() -> bool {
    std::env::var("TERM").is_ok_and(|term| term.starts_with("tmux"))
        || std::env::var("TERM_PROGRAM").is_ok_and(|program| program == "tmux")
}

/// Refitting into the fitted slot rounds to another size and re-sends the pixels every frame.
fn image_fit_area(x: u16, y: u16, width: u16) -> Rect {
    Rect::new(x, y, width, IMAGE_HEIGHT)
}

fn loaded_image_slot_rows(
    loaded: &mut crate::app::LoadedImage,
    width: u16,
    picker: &Picker,
) -> usize {
    if width == 0 {
        return 1;
    }

    let area = image_fit_area(0, 0, width);
    let height = match picker.protocol_type() {
        ProtocolType::Kitty => {
            let font_size = picker.font_size();
            loaded
                .kitty_placement(
                    (font_size.width, font_size.height),
                    area,
                    terminal_is_tmux(),
                )
                .map(|(placement, _, _)| placement.height)
        }
        _ => {
            let protocol = loaded.protocol_mut(picker);
            Some(protocol.size_for(Resize::Fit(None), area.as_size()).height)
        }
    };

    usize::from(height.unwrap_or(IMAGE_HEIGHT).clamp(1, IMAGE_HEIGHT))
}

pub(super) fn image_slot_rows_for_state(
    state: Option<&mut ImageState>,
    width: u16,
    picker: Option<&Picker>,
) -> usize {
    match state {
        Some(ImageState::Loaded(loaded)) => picker
            .map(|picker| loaded_image_slot_rows(loaded, width, picker))
            .unwrap_or(IMAGE_HEIGHT as usize),
        Some(state) => image_slot_rows(Some(&*state)),
        None => 1,
    }
}

pub(super) fn render_image_overlays(
    frame: &mut Frame,
    app: &App,
    image_positions: &[ImagePlacement],
    inner: Rect,
    scroll: usize,
) {
    if image_positions.is_empty() || app.agent_terminal_covers_frame(frame.area().width) {
        return;
    }

    let visible_height = inner.height as usize;
    let mut cache = app.image_cache().borrow_mut();
    for image in image_positions {
        let item_idx = &image.row;
        let url = &image.url;
        if *item_idx >= scroll + visible_height || item_idx.saturating_add(image.height) <= scroll {
            continue;
        }
        let Some(picker) = app.image_picker_ref() else {
            continue;
        };
        let Some(ImageState::Loaded(loaded)) = cache.get_mut(url) else {
            continue;
        };
        let slot_rows = image.height.min(u16::MAX as usize) as u16;
        let img_end = item_idx + usize::from(slot_rows);
        if *item_idx >= scroll + visible_height || img_end <= scroll {
            continue;
        }
        let screen_y = if *item_idx >= scroll {
            inner.y + (*item_idx - scroll) as u16
        } else {
            inner.y
        };
        let available_h = (inner.y + inner.height).saturating_sub(screen_y);
        let column = image.column.min(inner.width as usize) as u16;
        let width = image.width.min(usize::from(inner.width - column)) as u16;
        if width == 0 {
            continue;
        }
        let full_slot = if picker.protocol_type() == ProtocolType::Kitty {
            image_fit_area(inner.x + column, screen_y, width)
        } else {
            Rect::new(inner.x + column, screen_y, width, slot_rows)
        };
        let hidden_rows = u16::try_from(scroll.saturating_sub(*item_idx)).unwrap_or(u16::MAX);
        if loaded.render(
            frame,
            picker,
            full_slot,
            available_h,
            hidden_rows,
            !app.image_already_rendered(url),
        ) {
            app.mark_image_rendered(url);
            if app.conversation_media_url_at_cursor().as_deref() == Some(url.as_str())
                && app.diff_focus() == DiffFocus::DiffContent
                && app.pr_panel_view() != crate::types::PrPanelView::None
                && (app.diff_cursor() >= *item_idx && app.diff_cursor() < img_end)
            {
                let hint = if image.column > 0 {
                    " ←/→: select  zi: zoom "
                } else {
                    " zi: zoom "
                };
                let hint_width = unicode_width::UnicodeWidthStr::width(hint)
                    .min(usize::from(full_slot.width)) as u16;
                let hint_area = Rect::new(full_slot.x, screen_y, hint_width, 1);
                // Preserve any Kitty graphics transmit escape sequence carried by the
                // image's first cell so the overlay badge never swallows an image upload
                // (for example right after closing `zi` zoom while the cursor stays here).
                let kitty_prefix =
                    frame
                        .buffer_mut()
                        .cell((full_slot.x, screen_y))
                        .and_then(|cell| {
                            let sym = cell.symbol();
                            sym.find('\u{10EEEE}')
                                .filter(|&pos| pos > 0)
                                .map(|pos| sym[..pos].to_string())
                        });
                frame.render_widget(
                    Paragraph::new(hint).style(
                        Style::default()
                            .fg(crate::ui::theme::palette().overlay_badge_fg)
                            .bg(crate::ui::theme::palette().overlay_badge_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    hint_area,
                );
                if let Some(mut prefix) = kitty_prefix
                    && let Some(cell) = frame.buffer_mut().cell_mut((full_slot.x, screen_y))
                {
                    prefix.push_str(cell.symbol());
                    cell.set_symbol(&prefix);
                    cell.set_diff_option(ratatui::buffer::CellDiffOption::ForcedWidth(
                        std::num::NonZeroU16::MIN,
                    ));
                }
            }
        }
    }
}

/// Extract a mini diff snippet around a comment thread's target line.
pub(super) fn extract_code_context(
    thread: &crate::types::CommentThread,
    diff_files: &[crate::types::DiffFile],
    context_lines: usize,
) -> Vec<(crate::types::DiffLine, String)> {
    use crate::types::DiffLine as DL;

    let Some(file) = diff_files.iter().find(|f| f.path == thread.path) else {
        return Vec::new();
    };
    let Some(target_line) = thread.line.or(thread.original_line) else {
        return Vec::new();
    };
    let target_side = &thread.side;

    for hunk in &file.hunks {
        let Some((mut old_ln, mut new_ln)) = crate::types::parse_hunk_header(&hunk.header) else {
            continue;
        };
        for (i, dl) in hunk.lines.iter().enumerate() {
            let matches = match dl {
                DL::Context(_) => {
                    (target_side == "RIGHT" && new_ln == target_line)
                        || (target_side == "LEFT" && old_ln == target_line)
                }
                DL::Added(_) => target_side == "RIGHT" && new_ln == target_line,
                DL::Removed(_) => target_side == "LEFT" && old_ln == target_line,
                _ => false,
            };

            if matches {
                let start = i.saturating_sub(context_lines);
                let end = (i + context_lines + 1).min(hunk.lines.len());

                // Re-walk to compute line numbers for snippet
                let (mut s_old, mut s_new) =
                    crate::types::parse_hunk_header(&hunk.header).unwrap_or((1, 1));
                let mut result = Vec::new();
                for (j, line) in hunk.lines.iter().enumerate() {
                    if j >= start && j < end {
                        let ln_label = match line {
                            DL::Context(_) => format!("{s_new:>4}"),
                            DL::Added(_) => format!("{s_new:>4}"),
                            DL::Removed(_) => format!("{s_old:>4}"),
                            DL::Header(_) => "    ".to_string(),
                        };
                        result.push((line.clone(), ln_label));
                    }
                    match line {
                        DL::Context(_) => {
                            s_old += 1;
                            s_new += 1;
                        }
                        DL::Added(_) => s_new += 1,
                        DL::Removed(_) => s_old += 1,
                        _ => {}
                    }
                    if j >= end {
                        break;
                    }
                }
                return result;
            }

            match dl {
                DL::Context(_) => {
                    old_ln += 1;
                    new_ln += 1;
                }
                DL::Added(_) => new_ln += 1,
                DL::Removed(_) => old_ln += 1,
                _ => {}
            }
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn description_source_preserves_blank_lines_indentation_and_markdown() {
        let text = "# 日本語\n\n    code  \n\tindent\n| a | b |\n![alt](image.png)";
        let lines = description_source_lines(text, 80);
        let contents = lines.iter().map(Line::to_string).collect::<Vec<_>>();

        assert_eq!(
            contents,
            [
                "# 日本語",
                "",
                "    code  ",
                "    indent",
                "| a | b |",
                "![alt](image.png)"
            ]
        );
        assert_eq!(description_source_lines("", 80).len(), 0);
        let wrapped = description_source_lines("**日本語**", 4);
        assert!(wrapped.iter().all(|line| line.width() <= 4));
        assert_eq!(
            wrapped.iter().map(Line::to_string).collect::<String>(),
            "**日本語**"
        );
    }

    #[test]
    fn pr_description_uses_the_shared_markdown_width_limit() {
        assert_eq!(description_markdown_width(220, 2), 162);
        assert_eq!(description_markdown_width(120, 2), 120);
    }

    #[test]
    fn pr_description_mermaid_uses_the_content_width() {
        use ratatui::{Terminal, backend::TestBackend};

        let label = "x".repeat(70);
        let markdown = format!(
            "```mermaid\nflowchart TB\n  subgraph One\n    A[\"{label}\"]\n  end\n  subgraph Two\n    B[\"{label}\"]\n  end\n  One ~~~ Two\n```"
        );
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = markdown;
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(220, 40)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();
        let texts = (0..40)
            .map(|y| {
                (0..220)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        let one_row = texts.iter().position(|line| line.contains("One"));
        let two_row = texts.iter().position(|line| line.contains("Two"));

        assert_eq!(
            one_row.zip(two_row).map(|(one, two)| two > one),
            Some(true),
            "expected vertically stacked subgraphs, got: {texts:?}"
        );
    }

    #[test]
    fn description_html_table_shows_columns_without_duplicate_image_labels() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = r#"<table>
<tr><th>Before</th><th>After</th></tr>
<tr><td colspan="2">Street view</td></tr>
<tr><td><img src="https://example.com/before.png" alt="Before image"></td><td><img src="https://example.com/after.png" alt="After image"></td></tr>
</table>"#.into();
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(100, 50)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();
        let rows: Vec<String> = (0..50)
            .map(|y| {
                (0..100)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect();
        assert!(
            rows.iter()
                .any(|row| row.contains("Before") && row.contains("After")),
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.contains("Street view")),
            "{rows:?}"
        );
        assert!(
            !rows
                .iter()
                .any(|row| row.contains("[zi: zoom]") || row.contains("[Z: zoom]")),
            "{rows:?}"
        );
    }

    #[test]
    fn description_markdown_table_with_html_img_places_images_inside_cells() {
        use ratatui::{Terminal, backend::TestBackend};

        let urls = [
            "https://github.com/user-attachments/assets/11111111-1111-1111-1111-111111111111",
            "https://github.com/user-attachments/assets/22222222-2222-2222-2222-222222222222",
            "https://github.com/user-attachments/assets/33333333-3333-3333-3333-333333333333",
            "https://github.com/user-attachments/assets/44444444-4444-4444-4444-444444444444",
        ];
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = format!(
            "| | Before | After |\n\
             | --- | --- | --- |\n\
             | 登録 | <img width=\"800\" height=\"600\" alt=\"before\" src=\"{}\" /> | <img width=\"800\" height=\"600\" alt=\"after\" src=\"{}\" /> |\n\
             | 編集 | <img width=\"800\" height=\"600\" alt=\"before\" src=\"{}\" /> | <img width=\"800\" height=\"600\" alt=\"after\" src=\"{}\" /> |",
            urls[0], urls[1], urls[2], urls[3]
        );
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Halfblocks);
        app.set_image_picker(picker);
        for url in urls {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(400, 300)),
            ));
        }
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(100, 60)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let placements = app.conv_image_positions();
        assert_eq!(placements.len(), 4, "{placements:?}");
        assert_eq!(placements[0].row, placements[1].row);
        assert_eq!(placements[2].row, placements[3].row);
        assert!(placements[0].row < placements[2].row);
        assert!(placements[0].column > 1);
        assert!(placements[0].column + placements[0].width < placements[1].column);
        assert_eq!(placements[0].column, placements[2].column);
        assert_eq!(placements[1].column, placements[3].column);

        let rows: Vec<String> = (0..60)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0u16;
                while x < 100 {
                    let symbol = terminal.backend().buffer().cell((x, y)).unwrap().symbol();
                    line.push_str(symbol);
                    x += u16::try_from(unicode_width::UnicodeWidthStr::width(symbol).max(1))
                        .unwrap_or(1);
                }
                line
            })
            .collect();
        let header_y = rows
            .iter()
            .position(|row| row.contains("Before") && row.contains("After"))
            .expect("table header should be rendered");
        let create_y = rows
            .iter()
            .position(|row| row.contains("登録"))
            .expect("first data row should be rendered");
        let edit_y = rows
            .iter()
            .position(|row| row.contains("編集"))
            .expect("second data row should be rendered");
        assert!(header_y < create_y);
        assert!(create_y < edit_y);
        // `draw_conversation` has a 1-row top panel border, so item row `r` is at `y = r + 1`.
        assert_eq!(placements[0].row + 1, create_y);
        assert_eq!(placements[2].row + 1, edit_y);
    }

    #[test]
    fn description_markdown_table_with_kitty_badges_emits_all_rows_and_badge_cells_on_first_draw() {
        use ratatui::{Terminal, backend::TestBackend};

        let age_url = "https://example.com/age.png";
        let conf_1 = "https://example.com/conf-1.png";
        let conf_2 = "https://example.com/conf-2.png";
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = format!(
            "| Package | Change | Age | Confidence |\n\
             | --- | --- | --- | --- |\n\
             | [go.opentelemetry.io/otel/exporters/otlp/otlpmetric/otlpmetricgrpc](https://example.com/otel) | `v1.45.0` → `v1.48.0` | [![age]({age_url})](https://example.com/mc) | [![confidence]({conf_1})](https://example.com/mc) |\n\
             | [go.opentelemetry.io/otel/exporters/otlp/otlpmetric/otlpmetricgrpc](https://example.com/otel) | `v1.45.0` → `v1.48.0` | [![age]({age_url})](https://example.com/mc) | [![confidence]({conf_2})](https://example.com/mc) |"
        );
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);
        app.set_image_picker(picker);
        for (idx, url) in [age_url, conf_1, conf_2].into_iter().enumerate() {
            app.request_image_fetch(url);
            // Non-uniform pixels so the encoded PNG spans multiple terminal rows,
            // matching real badge images.
            let pixels = image::RgbaImage::from_fn(64, 16, |x, y| {
                let seed = (x.wrapping_mul(37) ^ y.wrapping_mul(91) ^ (idx as u32 * 53)) as u8;
                image::Rgba([seed, seed.wrapping_mul(3), seed.wrapping_add(77), 255])
            });
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::ImageRgba8(pixels)),
            ));
        }
        app.set_review_pr_for_test(pull_request);

        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let placements = app.conv_image_positions();
        assert_eq!(placements.len(), 4, "{placements:?}");

        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..30)
            .map(|y| {
                (0..120)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect();
        let version_rows = rows
            .iter()
            .filter(|row| row.contains("v1.45.0") && row.contains("v1.48.0"))
            .count();
        assert_eq!(
            version_rows, 2,
            "both data rows must emit their version numbers on first draw: {rows:#?}"
        );

        // `draw_conversation` has a 1-cell border around `content_area`.
        for placement in &placements {
            let y = (placement.row + 1) as u16;
            let start_x = (placement.column + 1) as u16;
            // 64x16 image at 8x16 font fits into 8x1 cells.
            for offset in 0..8u16 {
                let symbol = buf.cell((start_x + offset, y)).unwrap().symbol();
                assert!(
                    symbol.contains('\u{10EEEE}'),
                    "missing kitty placeholder at ({}, {y}) for {}: got {symbol:?}",
                    start_x + offset,
                    placement.url
                );
            }
        }
    }

    #[test]
    fn image_overlay_hint_shows_zi_zoom_shortcut() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_pr_for_test(crate::types::PullRequest::for_test("owner", "repo", 1));
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(app.diff_focus(), DiffFocus::DiffContent);

        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Halfblocks);
        app.set_image_picker(picker);

        let url = "https://example.com/image.png".to_string();
        app.set_conv_media_map(vec![Some(url.clone())]);
        app.request_image_fetch(&url);
        *app.image_cache().borrow_mut().get_mut(&url).unwrap() = ImageState::Loaded(Box::new(
            crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(80, 40)),
        ));

        for (column, expected) in [(0, " zi: zoom "), (4, " ←/→: select  zi: zoom ")] {
            let placement = ImagePlacement {
                row: 0,
                column,
                width: 40,
                height: 4,
                url: url.clone(),
            };
            let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
            terminal
                .draw(|frame| {
                    render_image_overlays(
                        frame,
                        &app,
                        std::slice::from_ref(&placement),
                        Rect::new(0, 0, 60, 10),
                        0,
                    )
                })
                .unwrap();
            let top_row: String = (0..60)
                .map(|x| terminal.backend().buffer().cell((x, 0)).unwrap().symbol())
                .collect();
            assert!(
                top_row.contains(expected),
                "column={column}: expected {expected:?} in {top_row:?}"
            );
            assert!(
                !top_row.contains("Z: zoom"),
                "column={column}: stale Z: zoom hint in {top_row:?}"
            );
        }
    }

    #[test]
    fn image_overlay_hint_preserves_kitty_transmit_sequence_on_first_cell() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_pr_for_test(crate::types::PullRequest::for_test("owner", "repo", 1));
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(app.diff_focus(), DiffFocus::DiffContent);

        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);
        app.set_image_picker(picker);

        let url = "https://example.com/mermaid.png".to_string();
        app.set_conv_media_map(vec![Some(url.clone())]);
        app.request_image_fetch(&url);
        *app.image_cache().borrow_mut().get_mut(&url).unwrap() = ImageState::Loaded(Box::new(
            crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(640, 256)),
        ));

        let placement = ImagePlacement {
            row: 0,
            column: 0,
            width: 60,
            height: 16,
            url: url.clone(),
        };
        let mut terminal = Terminal::new(TestBackend::new(60, 16)).unwrap();
        terminal
            .draw(|frame| {
                render_image_overlays(
                    frame,
                    &app,
                    std::slice::from_ref(&placement),
                    Rect::new(0, 0, 60, 16),
                    0,
                )
            })
            .unwrap();

        let first_cell = terminal.backend().buffer().cell((0, 0)).unwrap().symbol();
        assert!(
            first_cell.contains("a=T,U=1,"),
            "zi: zoom overlay wiped out Kitty transmit sequence on (0,0): got {first_cell:?}"
        );
        let top_row: String = (0..20)
            .map(|x| terminal.backend().buffer().cell((x, 0)).unwrap().symbol())
            .collect();
        assert!(
            top_row.contains(" zi: zoom "),
            "expected zi: zoom badge intact on row 0, got {top_row:?}"
        );
    }

    #[test]
    fn a_retried_image_keeps_the_row_it_already_has() {
        assert_eq!(
            image_slot_rows(Some(&ImageState::Loading { attempts: 0 })),
            1
        );
        assert_eq!(
            image_slot_rows(Some(&ImageState::Failed { retry_after: 40 })),
            1
        );
        assert_eq!(
            image_slot_rows(Some(&ImageState::Loading { attempts: 1 })),
            1
        );
        assert_eq!(image_slot_rows(Some(&ImageState::Video)), 1);
        assert_eq!(image_slot_rows(None), 1);
    }

    #[test]
    fn a_small_loaded_kitty_image_uses_its_fitted_height() {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);
        let mut loaded = crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(80, 20));

        assert_eq!(loaded_image_slot_rows(&mut loaded, 100, &picker), 1);
    }

    #[test]
    fn a_small_loaded_halfblock_image_uses_its_fitted_height() {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Halfblocks);
        let mut loaded = crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(80, 20));

        assert_eq!(loaded_image_slot_rows(&mut loaded, 100, &picker), 2);
    }

    #[test]
    fn a_large_loaded_image_keeps_the_slot_height_cap() {
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);
        let mut loaded = crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(1280, 720));

        assert_eq!(
            loaded_image_slot_rows(&mut loaded, 100, &picker),
            IMAGE_HEIGHT as usize
        );
    }

    #[test]
    fn a_kitty_image_settles_after_its_send_budget_at_any_slot_width() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Kitty);
        app.set_image_picker(picker);
        let url = "https://example.com/image.png".to_string();
        for (image_width, image_height) in [(420, 640), (1280, 720), (390, 844), (80, 20)] {
            for width in [15, 16, 33, 60, 100] {
                app.request_image_fetch(&url);
                *app.image_cache().borrow_mut().get_mut(&url).unwrap() =
                    ImageState::Loaded(Box::new(crate::app::LoadedImage::new(
                        image::DynamicImage::new_rgba8(image_width, image_height),
                    )));
                let mut terminal = Terminal::new(TestBackend::new(width, 40)).unwrap();
                for _ in 0..40 {
                    let height = image_slot_rows_for_state(
                        app.image_cache().borrow_mut().get_mut(&url),
                        width,
                        app.image_picker_ref(),
                    );
                    let placement = ImagePlacement {
                        row: 0,
                        column: 0,
                        width: usize::from(width),
                        height,
                        url: url.clone(),
                    };
                    terminal
                        .draw(|frame| {
                            render_image_overlays(
                                frame,
                                &app,
                                std::slice::from_ref(&placement),
                                Rect::new(0, 0, width, 40),
                                0,
                            )
                        })
                        .unwrap();
                }
                let mut cache = app.image_cache().borrow_mut();
                let Some(ImageState::Loaded(loaded)) = cache.get_mut(&url) else {
                    unreachable!()
                };
                assert_eq!(
                    loaded.kitty_send_state().map(|(sends_left, _)| sends_left),
                    Some(0),
                    "{image_width}x{image_height} in {width} columns keeps transmitting"
                );
            }
        }
    }

    #[test]
    fn markdown_block_intersects_visible_range() {
        assert!(should_render_markdown_block(true, 100, 8, 96, 20));
    }

    #[test]
    fn markdown_block_skips_far_offscreen_range() {
        assert!(!should_render_markdown_block(true, 600, 20, 10, 30));
    }

    #[test]
    fn markdown_block_always_renders_when_lazy_disabled() {
        assert!(should_render_markdown_block(false, 600, 20, 10, 30));
    }

    #[test]
    fn format_reactions_empty() {
        let reactions = HashMap::new();
        assert!(format_reactions(&reactions).is_none());
    }

    #[test]
    fn format_reactions_single() {
        let mut reactions = HashMap::new();
        reactions.insert("+1".to_string(), 3);
        let line = format_reactions(&reactions).unwrap();
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("\u{1f44d}3"));
    }

    #[test]
    fn format_reactions_multiple_ordered() {
        let mut reactions = HashMap::new();
        reactions.insert("heart".to_string(), 1);
        reactions.insert("+1".to_string(), 5);
        reactions.insert("eyes".to_string(), 2);
        let line = format_reactions(&reactions).unwrap();
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        // +1 should come before heart and eyes based on REACTION_EMOJI order
        let pos_thumbs = text.find('\u{1f44d}').unwrap();
        let pos_heart = text.find('\u{2764}').unwrap();
        let pos_eyes = text.find('\u{1f440}').unwrap();
        assert!(pos_thumbs < pos_heart);
        assert!(pos_heart < pos_eyes);
    }

    #[test]
    fn conversation_overview_meta_lines_align_labeled_rows() {
        let pr = crate::types::PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 1,
            title: "title".to_string(),
            body: String::new(),
            author: "author".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: String::new(),
            updated_at: String::new(),
            closed_at: None,
            checks_state: crate::types::ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: vec![crate::types::PrLabel {
                name: "bug".to_string(),
                color: Some((228, 104, 118)),
            }],
            review_state: crate::types::ReviewState::Other,
            draft: false,
            reviewers: vec![
                crate::types::ReviewerInfo {
                    login: "alice".to_string(),
                    state: crate::types::ReviewerState::Approved,
                    is_bot: false,
                    is_team: false,
                },
                crate::types::ReviewerInfo {
                    login: "copilot".to_string(),
                    state: crate::types::ReviewerState::Commented,
                    is_bot: true,
                    is_team: false,
                },
                crate::types::ReviewerInfo {
                    login: "backend".to_string(),
                    state: crate::types::ReviewerState::Pending,
                    is_bot: false,
                    is_team: false,
                },
                crate::types::ReviewerInfo {
                    login: "bob".to_string(),
                    state: crate::types::ReviewerState::ChangesRequested,
                    is_bot: false,
                    is_team: false,
                },
            ],
            check_runs: Vec::new(),
            head_ref_name: "feature/meta".to_string(),
            head_oid: String::new(),
            base_ref_name: "main".to_string(),
            stacked_base_ref_name: String::new(),
            stack_number: None,
            stack_size: None,
            stack_position: None,
            additions: 0,
            deletions: 0,
            changed_files: 0,
            directly_requested: false,
            assignees: Vec::new(),
            conflicting: false,
            review_decision: Some("CHANGES_REQUESTED".to_string()),
            merge_state_status: None,
            comment_count: 0,
            commit_count: 0,
            review_thread_count: 0,
            unresolved_review_thread_count: 0,
            unresolved_threads_hydrated: false,
            merge_queue_position: None,
            merge_queue_state: None,
            auto_merge_enabled: false,
            required_approving_review_count: 2,
            requires_code_owner_reviews: true,
            reactions: Default::default(),
        };

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), true, None, Some("⠋"));
        let text: Vec<String> = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        assert_eq!(
            text[0],
            "│ Status    ⠋ checks · ✗ changes requested 1 · ⠋ threads · ? merge status  → address feedback"
        );
        assert_eq!(text[1], "│ Branch    main ← feature/meta");
        assert_eq!(text[2], "│ Reviewers ✓ alice ○ backend ✗ bob (1/2)");
        assert_eq!(text[3], "│ Owners    ⠋ loading...");
        assert_eq!(text[4], "│ Labels    [bug]");

        assert_eq!(
            lines[1].spans.last().unwrap().style.fg,
            Some(meta_value_fg())
        );
        assert_eq!(
            lines[4].spans.last().unwrap().style.fg,
            Some(crate::ui::label_color(crate::ui::theme::red()))
        );
        assert_eq!(
            lines[2].spans.last().unwrap().style.fg,
            Some(crate::ui::theme::dark_gray())
        );
        assert!(lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "✗ changes requested 1"
                && span.style.fg == Some(crate::ui::theme::red())
        }));
        assert!(lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "address feedback"
                && span.style.fg == Some(crate::ui::theme::cyan())
        }));

        let reviewer_colors: Vec<_> = lines[2]
            .spans
            .iter()
            .skip(2)
            .take(3)
            .map(|span| span.style.fg)
            .collect();
        assert_eq!(
            reviewer_colors,
            vec![
                Some(crate::ui::theme::green()),
                Some(crate::ui::theme::yellow()),
                Some(crate::ui::theme::red()),
            ]
        );
    }

    #[test]
    fn description_reaction_lines_follow_the_card_bar() {
        let card_bar = Span::raw("│ ");
        assert!(description_reaction_lines(&HashMap::new(), &card_bar, true).is_empty());

        let reactions = HashMap::from([("+1".to_string(), 2), ("eyes".to_string(), 1)]);
        let text = |after_content| -> Vec<String> {
            description_reaction_lines(&reactions, &card_bar, after_content)
                .iter()
                .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
                .collect()
        };

        assert_eq!(
            text(true),
            vec!["│ ".to_string(), "│ \u{1f44d}2 \u{1f440}1".to_string()]
        );
        assert_eq!(text(false), vec!["│ \u{1f44d}2 \u{1f440}1".to_string()]);
    }

    #[test]
    fn conversation_overview_meta_lines_folds_stack_position_into_branch_row() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 1);
        pr.head_ref_name = "feature/child".to_string();
        pr.base_ref_name = "feature/parent".to_string();
        pr.stack_number = Some(42);
        pr.stack_size = Some(3);
        pr.stack_position = Some(2);

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), false, None, None);
        let text: Vec<String> = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        assert_eq!(
            text,
            vec!["│ Branch    feature/parent ← feature/child  ·  stack 2/3"]
        );
    }

    #[test]
    fn conversation_overview_meta_lines_omits_stack_when_size_is_missing() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 1);
        pr.head_ref_name = "feature/child".to_string();
        pr.stack_position = Some(2);
        pr.stack_size = None;

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), false, None, None);
        assert_eq!(meta_text(&lines), vec!["│ Branch    feature/child"]);
    }

    #[test]
    fn conversation_overview_shows_colored_failing_check_counts_before_the_description() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.head_ref_name = "feature/checks".to_string();
        pr.status_hydrated = true;
        pr.checks_state = crate::types::ChecksState::Failure;
        pr.check_runs = vec![
            crate::types::CheckRun {
                name: "test".to_string(),
                state: crate::types::ChecksState::Failure,
                status: String::new(),
                details_url: String::new(),
                conclusion: "FAILURE".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
            crate::types::CheckRun {
                name: "lint".to_string(),
                state: crate::types::ChecksState::Success,
                status: String::new(),
                details_url: String::new(),
                conclusion: "SUCCESS".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
        ];
        pr.unresolved_threads_hydrated = true;
        pr.merge_state_status = Some("CLEAN".to_string());
        pr.review_decision = Some("APPROVED".to_string());

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), true, None, None);
        let text = meta_text(&lines);

        assert_eq!(text[0], "│ Status    ✗ 1/2 checks  → fix checks");
        assert_eq!(text[1], "│ Branch    feature/checks");
        assert!(lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "✗ 1/2 checks"
                && span.style.fg == Some(crate::ui::theme::red())
                && span.style.add_modifier.contains(Modifier::BOLD)
        }));
    }

    #[test]
    fn conversation_overview_distinguishes_pending_only_checks_from_running_checks() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.head_ref_name = "feature/checks".to_string();
        pr.status_hydrated = true;
        pr.checks_state = crate::types::ChecksState::Pending;
        pr.check_runs = vec![
            crate::types::CheckRun {
                name: "lint".to_string(),
                state: crate::types::ChecksState::Success,
                status: "COMPLETED".to_string(),
                details_url: String::new(),
                conclusion: "SUCCESS".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
            crate::types::CheckRun {
                name: "deploy-approval".to_string(),
                state: crate::types::ChecksState::Pending,
                status: "WAITING".to_string(),
                details_url: String::new(),
                conclusion: String::new(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
        ];
        pr.unresolved_threads_hydrated = true;
        pr.merge_state_status = Some("BLOCKED".to_string());
        pr.review_decision = Some("APPROVED".to_string());

        let pending_lines =
            conversation_overview_meta_lines(&pr, &Span::raw("│ "), true, None, None);
        assert!(pending_lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "‖ 1/2 pending"
                && span.style.fg == Some(crate::ui::theme::blue())
        }));

        let nerd_lines = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let mut nerd_pr = pr.clone();
            nerd_pr.unresolved_review_thread_count = 2;
            conversation_overview_meta_lines(&nerd_pr, &Span::raw("│ "), true, None, None)
        });
        assert!(nerd_lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "\u{ead1} 1/2 pending"
                && span.style.fg == Some(crate::ui::theme::blue())
        }));
        assert!(
            nerd_lines[0]
                .spans
                .iter()
                .any(|span| { span.content.as_ref() == "\u{ec0a} 2 unresolved" })
        );
        let nerd_ready = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let mut ready_pr = pr.clone();
            ready_pr.checks_state = crate::types::ChecksState::Success;
            ready_pr.merge_state_status = Some("CLEAN".to_string());
            ready_pr.check_runs.clear();
            conversation_overview_meta_lines(&ready_pr, &Span::raw("│ "), true, None, None)
        });
        assert!(
            nerd_ready[0]
                .spans
                .iter()
                .any(|span| { span.content.as_ref() == "\u{eab2} ready to merge" })
        );
        let nerd_merged = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let mut merged_pr = pr.clone();
            merged_pr.state = crate::types::PrState::Merged;
            conversation_overview_meta_lines(&merged_pr, &Span::raw("│ "), true, None, None)
        });
        assert!(
            nerd_merged[0]
                .spans
                .iter()
                .any(|span| { span.content.as_ref() == "\u{eafe} merged" })
        );

        pr.check_runs.push(crate::types::CheckRun {
            name: "test".to_string(),
            state: crate::types::ChecksState::Pending,
            status: "IN_PROGRESS".to_string(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: Some("2026-07-21T10:00:00Z".to_string()),
            completed_at: None,
            output_summary: String::new(),
        });
        let running_lines =
            conversation_overview_meta_lines(&pr, &Span::raw("│ "), true, None, None);
        assert!(running_lines[0].spans.iter().any(|span| {
            span.content.as_ref() == "○ 2/3 checks"
                && span.style.fg == Some(crate::ui::theme::yellow())
        }));

        assert_eq!(ci_summary_label(&pr), "Checks in progress");
        assert_eq!(ci_run_duration_label(&pr.check_runs[1]), "(waiting)");
        assert_eq!(ci_run_duration_label(&pr.check_runs[2]), "(running)");

        pr.check_runs.pop();
        assert_eq!(ci_summary_label(&pr), "Checks pending");
    }

    #[test]
    fn conversation_overview_hides_readiness_when_the_caller_asks() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.head_ref_name = "local".to_string();
        pr.status_hydrated = true;
        pr.checks_state = crate::types::ChecksState::Failure;

        let lines = conversation_overview_meta_lines(&pr, &Span::raw("│ "), false, None, None);
        assert!(lines.iter().all(|line| {
            line.spans
                .iter()
                .all(|span| !span.content.as_ref().contains("Status"))
        }));
    }

    fn meta_text(lines: &[Line<'static>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    fn owner_group(owners: &[&str], approved: bool) -> rui_core::codeowners::OwnerGroup {
        rui_core::codeowners::OwnerGroup {
            owners: owners.iter().map(|owner| owner.to_string()).collect(),
            approved,
        }
    }

    fn review_rows(groups: Option<&[rui_core::codeowners::OwnerGroup]>) -> Vec<Line<'static>> {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.required_approving_review_count = 1;
        pr.requires_code_owner_reviews = true;
        conversation_overview_meta_lines(&pr, &Span::raw("│ "), false, groups, Some("⠋"))
    }

    #[test]
    fn owners_row_marks_each_group_like_the_reviewers_row() {
        let groups = vec![
            owner_group(&["org/infra", "org/web"], false),
            owner_group(&["org/mobile"], false),
            owner_group(&["org/backend"], true),
        ];
        let lines = review_rows(Some(&groups));

        assert_eq!(
            meta_text(&lines),
            vec![
                "│ Reviewers 0/1 required",
                "│ Owners    ✓ backend ○ mobile ○ infra/web ",
            ]
        );
        let colors: Vec<_> = lines[1]
            .spans
            .iter()
            .skip(2)
            .map(|span| span.style.fg)
            .collect();
        assert_eq!(
            colors,
            vec![
                Some(crate::ui::theme::green()),
                Some(crate::ui::theme::yellow()),
                Some(crate::ui::theme::yellow()),
            ]
        );
    }

    #[test]
    fn owners_row_shows_none_when_required_and_no_changed_file_has_an_owner() {
        assert_eq!(
            meta_text(&review_rows(Some(&[]))),
            vec!["│ Reviewers 0/1 required", "│ Owners    none"]
        );
    }

    #[test]
    fn owners_row_is_shown_by_default_while_code_owners_are_loading() {
        assert_eq!(
            meta_text(&review_rows(None)),
            vec!["│ Reviewers 0/1 required", "│ Owners    ⠋ loading..."]
        );
    }

    #[test]
    fn change_overview_lines_render_change_map_tree_ratio_bar_and_footer() {
        let overview = crate::review_overview::ReviewOverview {
            substantive_files: 20,
            mechanical_files: 0,
            low_signal_files: 0,
            generated_files: 7,
            renames: vec![("load_config".into(), "read_config".into())],
            key_symbols: Vec::new(),
            total_key_symbols: 25,
            clusters: vec![vec![0, 1, 2]],
            shared_root_prefix: Some("services/acme/catalog/internal".into()),
            packages: vec![
                crate::review_overview::ChangeMapPackage {
                    package: "domain/item".into(),
                    lead_file_index: 0,
                    lead_file_name: "update_item.go".into(),
                    other_file_count: 0,
                    first_other_file_index: None,
                    added: 142,
                    removed: 18,
                    symbols: vec![
                        crate::review_overview::OverviewSymbol {
                            file_index: 0,
                            diff_idx: 3,
                            kind: "func",
                            name: "UpdateItem".into(),
                            signature: "func UpdateItem()".into(),
                            path: "services/acme/catalog/internal/domain/item/update_item.go"
                                .into(),
                            fan_in: 9,
                        },
                        crate::review_overview::OverviewSymbol {
                            file_index: 0,
                            diff_idx: 12,
                            kind: "type",
                            name: "ItemUpdater".into(),
                            signature: "type ItemUpdater interface{}".into(),
                            path: "services/acme/catalog/internal/domain/item/update_item.go"
                                .into(),
                            fan_in: 1,
                        },
                    ],
                    uses_packages: vec![],
                    used_by_packages: vec!["handler/grpc".into()],
                    moved_with_packages: vec![],
                },
                crate::review_overview::ChangeMapPackage {
                    package: "handler/grpc".into(),
                    lead_file_index: 1,
                    lead_file_name: "item_v1_update.go".into(),
                    other_file_count: 2,
                    first_other_file_index: Some(2),
                    added: 96,
                    removed: 4,
                    symbols: vec![crate::review_overview::OverviewSymbol {
                        file_index: 1,
                        diff_idx: 5,
                        kind: "func",
                        name: "HandleUpdate".into(),
                        signature: "func HandleUpdate()".into(),
                        path: "services/acme/catalog/internal/handler/grpc/item_v1_update.go"
                            .into(),
                        fan_in: 8,
                    }],
                    uses_packages: vec!["domain/item".into()],
                    used_by_packages: vec![],
                    moved_with_packages: vec![],
                },
            ],
            total_packages: 3,
            linked_file_count: 10,
        };

        // Loading state occupies exactly 1 row so layout never shifts once diff finishes.
        let loading_rows = conversation_change_overview_loading_rows(&Span::raw("│ "), "⠋");
        assert_eq!(loading_rows.len(), 1);
        assert_eq!(
            meta_text(&[loading_rows[0].line.clone()])[0],
            "│ ▸ Change Map  ⠋ loading..."
        );
        assert_eq!(loading_rows[0].jump_target, None);

        // Collapsed state (default) occupies the same 1 row and toggles on Enter.
        let collapsed_rows =
            conversation_change_overview_rows(&overview, &Span::raw("│ "), 96, false);
        assert_eq!(collapsed_rows.len(), 1);
        let collapsed_text = meta_text(&[collapsed_rows[0].line.clone()]);
        assert!(collapsed_text[0].contains("▸ Change Map"));
        assert!(collapsed_text[0].contains('━') && collapsed_text[0].contains('─'));
        assert!(!collapsed_text[0].contains('█') && !collapsed_text[0].contains('░'));
        assert!(collapsed_text[0].contains("20 core") && collapsed_text[0].contains("7 gen"));
        assert!(collapsed_text[0].contains("(Enter)"));
        assert_eq!(
            collapsed_rows[0].jump_target,
            Some(crate::app::ConversationJumpTarget::ToggleChangeMap)
        );

        // Expanded state renders the full tree with toggle on header and jump targets on rows.
        let rows = conversation_change_overview_rows(&overview, &Span::raw("│ "), 96, true);
        let lines: Vec<Line<'static>> = rows.iter().map(|row| row.line.clone()).collect();
        let rendered = meta_text(&lines);
        assert!(rendered[0].contains("▾ Change Map"));
        assert!(rendered[0].contains('━') && rendered[0].contains('─'));
        assert!(!rendered[0].contains('█') && !rendered[0].contains('░'));
        assert!(rendered[0].contains("20 core") && rendered[0].contains("7 gen"));
        assert!(rendered[0].contains("root: services/acme/catalog/internal/"));
        let narrow_rows = conversation_change_overview_rows(&overview, &Span::raw("│ "), 80, true);
        let narrow_header = meta_text(&[narrow_rows[0].line.clone()]);
        assert!(narrow_header[0].contains("root: services/…/internal/"));
        assert_eq!(
            rows[0].jump_target,
            Some(crate::app::ConversationJumpTarget::ToggleChangeMap)
        );
        assert!(
            rendered[1].contains("Reading order: base → caller")
                && rendered[1].contains("Enter: jump")
        );
        assert!(
            rendered
                .iter()
                .any(|row| row.contains("load_config → read_config"))
        );
        assert!(rendered.iter().any(|row| {
            row.contains("1. domain/item/")
                && row.contains("update_item.go")
                && row.contains("+142 -18")
                && row.contains("used by handler/grpc")
                && !row.contains("← used by")
        }));
        assert!(rendered.iter().any(|row| {
            row.contains("2. handler/grpc/")
                && row.contains("item_v1_update.go")
                && row.contains("uses domain/item")
        }));
        assert!(rendered.iter().any(|row| {
            row.contains("├─ func UpdateItem") && row.contains("9 refs") && !row.contains("←9")
        }));
        assert!(rendered.iter().any(|row| {
            row.contains("└─ type ItemUpdater") && row.contains("1 ref") && !row.contains("1 refs")
        }));
        assert!(rendered.iter().any(|row| row.contains("└─ +2 other files")));
        let footer = rendered.last().unwrap();
        assert!(footer.contains("+22 symbols (gs outline)"));
        assert!(footer.contains("+1 more package"));
        assert!(footer.contains("10 linked files across 3 packages"));

        // Verify jump targets on package, symbol, other-files, and footer rows.
        let pkg1_idx = rendered
            .iter()
            .position(|row| row.contains("1. domain/item/"))
            .unwrap();
        assert_eq!(
            rows[pkg1_idx].jump_target,
            Some(crate::app::ConversationJumpTarget::File(0))
        );
        let sym_idx = rendered
            .iter()
            .position(|row| row.contains("func UpdateItem"))
            .unwrap();
        assert_eq!(
            rows[sym_idx].jump_target,
            Some(crate::app::ConversationJumpTarget::Symbol {
                file_index: 0,
                diff_idx: 3,
                name: "UpdateItem".into(),
            })
        );
        let other_idx = rendered
            .iter()
            .position(|row| row.contains("+2 other files"))
            .unwrap();
        assert_eq!(
            rows[other_idx].jump_target,
            Some(crate::app::ConversationJumpTarget::File(2))
        );
        assert_eq!(
            rows.last().unwrap().jump_target,
            Some(crate::app::ConversationJumpTarget::SymbolOutline)
        );
    }

    #[test]
    fn change_overview_rows_stay_single_non_expandable_line_when_no_structural_signal() {
        let overview = crate::review_overview::ReviewOverview {
            substantive_files: 1,
            ..Default::default()
        };
        let rows = conversation_change_overview_rows(&overview, &Span::raw("│ "), 80, false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].jump_target, None);
        let text = meta_text(&[rows[0].line.clone()]);
        assert!(text[0].contains("Change Map") && text[0].contains("1 core"));
        assert!(!text[0].contains("(Enter)"));
    }

    #[test]
    fn change_ratio_bar_uses_slim_lines_matching_progress_bar_style() {
        let spans = change_ratio_bar_spans(1, 0, 0, 2, 8);
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "━━━─────");
        assert_eq!(spans[0].style.fg, Some(crate::ui::theme::green()));
        assert_eq!(spans[1].style.fg, Some(crate::ui::theme::border()));

        let all_buckets = change_ratio_bar_spans(10, 4, 2, 4, 8);
        let all_text: String = all_buckets.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(all_text, "━━━━━───");
        assert_eq!(all_buckets.len(), 4);
        assert_eq!(all_buckets[0].style.fg, Some(crate::ui::theme::green()));
        assert_eq!(all_buckets[1].style.fg, Some(crate::ui::theme::cyan()));
        assert_eq!(all_buckets[2].style.fg, Some(crate::ui::theme::dark_gray()));
        assert_eq!(all_buckets[3].style.fg, Some(crate::ui::theme::border()));
    }

    #[test]
    fn conversation_section_header_fills_available_width_with_rule() {
        let header = conversation_section_header(&Span::raw(" "), "Description", 30);
        let text: String = header.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.starts_with(" ── Description ──"), "{text:?}");
        assert_eq!(super::super::helpers::display_width(&text), 30);
        assert_eq!(
            header.spans[2].style.fg,
            Some(crate::ui::theme::tree_group()),
            "section divider label should stay quieter than description content"
        );
    }

    #[test]
    fn description_header_leaves_a_blank_line_before_markdown_heading() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.head_ref_name = "feat/demo".to_string();
        pull_request.body = "## What\n\nDetails here".to_string();
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..20)
            .map(|y| {
                (0..80)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect();
        let desc_row = rows
            .iter()
            .position(|line| line.contains("── Description"))
            .expect("Description header should render");
        let what_row = rows
            .iter()
            .position(|line| line.contains("What"))
            .expect("What heading should render");
        assert!(
            what_row >= desc_row + 2,
            "expected a blank line between Description header (row {desc_row}) and What (row {what_row}):\n{}",
            rows.join("\n")
        );
        let what_col = rows[what_row].find("What").unwrap() as u16;
        assert_eq!(
            buf.cell((what_col, what_row as u16)).unwrap().fg,
            crate::ui::theme::yellow()
        );
    }

    #[test]
    fn pr_description_uses_white_body_color() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = "Description body line".to_string();
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pull_request);
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let (row, col) = (0..20)
            .find_map(|y| {
                let line = (0..80)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>();
                line.find("Description body line").map(|x| (y, x as u16))
            })
            .expect("description body should be rendered");

        assert_eq!(buf.cell((col, row)).unwrap().fg, crate::ui::theme::white());

        let source_lines = description_source_lines("Description source line", 80);
        assert_eq!(
            source_lines[0].spans[0].style.fg,
            Some(crate::ui::theme::white())
        );
    }

    #[test]
    fn overview_renders_title_and_clickable_pr_facet_views_row() {
        use crate::app::screen_links::ClickTarget;
        use ratatui::{Terminal, backend::TestBackend};

        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 3;
        pr.body = "PR overview body".to_string();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pr);
        app.set_timeline_for_test(vec![crate::types::TimelineEntry::CommitEvent {
            short_sha: "abc1234".to_string(),
            author: "alice".to_string(),
            message_headline: "init".to_string(),
            committed_at: "2026-01-01T00:00:00Z".to_string(),
        }]);

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..20)
            .map(|y| {
                (0..100)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect();
        assert!(rows[0].contains("Overview"), "{}", rows[0]);
        let (views_row, views_text) = rows
            .iter()
            .enumerate()
            .find(|(_, line)| line.contains("Views"))
            .expect("Views facet row in Overview");
        assert!(views_text.contains("vc Checks ✓"), "{views_text}");
        assert!(views_text.contains("vt Comments ● 3"), "{views_text}");
        assert!(!views_text.contains("gl Activity"), "{views_text}");
        assert!(views_text.contains("vl Commits"), "{views_text}");

        let col_of = |needle: &str| {
            let byte_idx = views_text.find(needle).unwrap();
            unicode_width::UnicodeWidthStr::width(&views_text[..byte_idx]) as u16
        };
        assert_eq!(
            app.click_target_at(col_of("vc Checks"), views_row as u16),
            Some(ClickTarget::ReviewOpenCi)
        );
        assert_eq!(
            app.click_target_at(col_of("vt Comments"), views_row as u16),
            Some(ClickTarget::ReviewOpenComments)
        );
        assert_eq!(
            app.click_target_at(col_of("vl Commits"), views_row as u16),
            Some(ClickTarget::ReviewOpenCommits)
        );
    }

    #[test]
    fn overview_facet_rows_wrap_cleanly_on_narrow_panes() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 7);
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 2;

        let prefix = Span::raw(" ");
        let (lines, clicks) = conversation_overview_facet_rows(
            &pr,
            &prefix,
            34,
            &OverviewFacetContext {
                is_local: false,
                total_comments: 2,
                comments_loading: false,
                spinner: "◦",
                commit_count: 4,
            },
        );
        assert!(lines.len() >= 2, "expected wrapping on 34 cols: {lines:?}");
        assert_eq!(clicks.len(), 3);
    }

    #[test]
    fn description_callout_renders_continuous_border_and_indented_wrapped_list_items() {
        use ratatui::{Terminal, backend::TestBackend, style::Color};

        let important_fg = Color::Rgb(130, 80, 223);
        let mut pull_request = crate::types::PullRequest::for_test("owner", "repo", 1);
        pull_request.body = concat!(
            "> [!IMPORTANT]\n",
            "> マージの前に要確認\n",
            ">\n",
            "> - [#123 feat(router)](https://example.com/pull/123) 課題番号 (`ISSUE-12345`) を、`tracker` に登録する\n",
            "> - CI チェックの完了を確認した\n",
            ">\n",
            "> マージすると dev に反映されます\n",
        )
        .to_string();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_review_pr_for_test(pull_request);

        let width = 44u16;
        let height = 24u16;
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| draw_conversation(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let rows: Vec<String> = (0..height)
            .map(|y| {
                let mut text = String::new();
                let mut x = 0u16;
                while x < width {
                    let sym = buf.cell((x, y)).unwrap().symbol();
                    text.push_str(sym);
                    let w = unicode_width::UnicodeWidthStr::width(sym).max(1) as u16;
                    x = x.saturating_add(w);
                }
                text
            })
            .collect();

        let start_row = rows
            .iter()
            .position(|row| row.contains("Important"))
            .unwrap_or_else(|| panic!("Important header not rendered:\n{}", rows.join("\n")));
        let end_row = rows
            .iter()
            .position(|row| row.contains("マージすると"))
            .unwrap_or_else(|| panic!("callout footer not rendered:\n{}", rows.join("\n")));
        let border_col = (0..width)
            .find(|&x| buf.cell((x, start_row as u16)).unwrap().symbol() == "▎")
            .unwrap_or_else(|| panic!("missing callout border:\n{}", rows.join("\n")));

        // Every row inside the callout (including blank separators and wrapped list items)
        // must keep the continuous purple vertical border at the same column.
        for row in start_row..=end_row {
            let cell = buf.cell((border_col, row as u16)).unwrap();
            assert_eq!(
                cell.symbol(),
                "▎",
                "broken callout border at row {row}:\n{}",
                rows.join("\n")
            );
            assert_eq!(
                cell.fg,
                important_fg,
                "wrong callout border color at row {row}:\n{}",
                rows.join("\n")
            );
        }

        // Wrapped continuation of the bullet item must start indented after `▎     `.
        let wrapped_row = rows[start_row..=end_row]
            .iter()
            .position(|row| row.contains("tracker"))
            .map(|offset| start_row + offset)
            .unwrap_or_else(|| panic!("wrapped tracker row not rendered:\n{}", rows.join("\n")));
        for col in (border_col + 1)..=(border_col + 5) {
            assert_eq!(
                buf.cell((col, wrapped_row as u16)).unwrap().symbol(),
                " ",
                "wrapped callout list row {wrapped_row} missing hanging indent at col {col}:\n{}",
                rows.join("\n")
            );
        }
    }

    #[test]
    fn conversation_status_and_change_map_icons_adapt_to_nerd_mode() {
        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 1);
        pr.checks_state = crate::types::ChecksState::Success;
        pr.unresolved_threads_hydrated = true;

        for (merge_state, expected_unicode, expected_nerd) in [
            ("DIRTY", "✗ conflicts", "\u{ea76} conflicts"),
            ("BEHIND", "↓ behind", "\u{ea9a} behind"),
            ("UNSTABLE", "! unstable", "\u{ea6c} unstable"),
            (
                "HAS_HOOKS",
                "○ waiting on hooks",
                "\u{eb7c} waiting on hooks",
            ),
            ("BLOCKED", "✗ blocked", "\u{ea76} blocked"),
            ("UNKNOWN", "? merge status", "\u{eb32} merge status"),
        ] {
            pr.merge_state_status = Some(merge_state.to_string());
            let unicode = conversation_status_spans(&pr, None);
            assert!(
                unicode
                    .iter()
                    .any(|s| s.content.as_ref() == expected_unicode),
                "unicode for {merge_state}: {unicode:?}"
            );
            let nerd = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
                conversation_status_spans(&pr, None)
            });
            assert!(
                nerd.iter().any(|s| s.content.as_ref() == expected_nerd),
                "nerd for {merge_state}: {nerd:?}"
            );
        }

        let overview = crate::review_overview::ReviewOverview {
            substantive_files: 1,
            renames: vec![("old.rs".to_string(), "new.rs".to_string())],
            ..Default::default()
        };
        let nerd_loading = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            conversation_change_overview_loading_rows(&Span::raw("│ "), "⠋")
        });
        let loading_text: String = nerd_loading[0]
            .line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(
            loading_text.contains("\u{eab6} Change Map"),
            "{loading_text}"
        );

        let nerd_expanded = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            conversation_change_overview_rows(&overview, &Span::raw("│ "), 80, true)
        });
        let header_text: String = nerd_expanded[0]
            .line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(header_text.contains("\u{eab4} Change Map"), "{header_text}");
        let rename_text: String = nerd_expanded[1]
            .line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(
            rename_text.contains("\u{eae0} old.rs \u{ea9c} new.rs"),
            "{rename_text}"
        );

        let mut review_pr = crate::types::PullRequest::for_test("owner", "repo", 2);
        review_pr.base_ref_name = "main".to_string();
        review_pr.head_ref_name = "feat".to_string();
        review_pr.checks_state = crate::types::ChecksState::Pending;
        review_pr.review_decision = Some("REVIEW_REQUIRED".to_string());
        review_pr.required_approving_review_count = 1;
        review_pr.status_hydrated = true;
        review_pr.unresolved_threads_hydrated = true;
        review_pr.reviewers = vec![crate::types::ReviewerInfo {
            login: "backend".to_string(),
            state: crate::types::ReviewerState::Pending,
            is_bot: false,
            is_team: true,
        }];
        let owners = vec![
            rui_core::codeowners::OwnerGroup {
                owners: vec!["@org/backend".to_string()],
                approved: false,
            },
            rui_core::codeowners::OwnerGroup {
                owners: vec!["@org/infra".to_string()],
                approved: true,
            },
        ];
        let nerd_meta = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            meta_text(&conversation_overview_meta_lines(
                &review_pr,
                &Span::raw("│ "),
                true,
                Some(&owners),
                None,
            ))
        });
        assert!(
            nerd_meta[0].contains("\u{eabc} checks pending")
                && nerd_meta[0].contains("\u{ea70} review 0/1")
                && nerd_meta[0].contains("\u{ea9c} waiting on review"),
            "{:?}",
            nerd_meta[0]
        );
        assert!(
            nerd_meta[1].contains("main \u{ea9b} feat"),
            "{:?}",
            nerd_meta[1]
        );
        assert!(
            nerd_meta[2].contains("\u{eb7c} backend"),
            "{:?}",
            nerd_meta[2]
        );
        assert!(
            nerd_meta[3].contains("\u{eb77} infra") && nerd_meta[3].contains("\u{eb53} backend"),
            "{:?}",
            nerd_meta[3]
        );
    }

    fn build_large_image_table_app(row_count: usize) -> (App, String) {
        let mut body = String::from("| Row | Before | After |\n| --- | --- | --- |\n");
        let mut urls = Vec::new();
        for idx in 0..row_count {
            let before = format!("https://example.com/table-before-{idx}.png");
            let after = format!("https://example.com/table-after-{idx}.png");
            body.push_str(&format!(
                "| row-{idx} | <img width=\"400\" height=\"300\" alt=\"before-{idx}\" src=\"{before}\" /> | <img width=\"400\" height=\"300\" alt=\"after-{idx}\" src=\"{after}\" /> |\n"
            ));
            urls.push(before);
            urls.push(after);
        }

        let mut pr = crate::types::PullRequest::for_test("owner", "repo", 1);
        pr.body = body.clone();

        let mut app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        #[allow(deprecated)]
        let mut picker = Picker::from_fontsize((8, 16).into());
        picker.set_protocol_type(ProtocolType::Halfblocks);
        app.set_image_picker(picker);
        for url in &urls {
            app.request_image_fetch(url);
            *app.image_cache().borrow_mut().get_mut(url).unwrap() = ImageState::Loaded(Box::new(
                crate::app::LoadedImage::new(image::DynamicImage::new_rgba8(400, 300)),
            ));
        }
        app.set_review_pr_for_test(pr);
        app.set_diff_files_for_test(vec![crate::types::DiffFile::from_status(
            "README.md",
            "modified",
        )]);
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        (app, body)
    }

    fn buffer_rows(terminal: &ratatui::Terminal<ratatui::backend::TestBackend>) -> Vec<String> {
        let buf = terminal.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn large_image_table_in_description_scrolls_to_bottom_without_snapping_back() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let (mut app, _) = build_large_image_table_app(15);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        let initial_total = app.pr_panel_total_lines();
        assert!(
            initial_total > 120,
            "expected large rendered table height, got {initial_total}"
        );
        let expected_max_scroll = initial_total.saturating_sub(26);

        // Step-by-step scrolling down with Ctrl+d must keep advancing and never snap to top.
        let mut prev_scroll = app.diff_scroll();
        for _ in 0..25 {
            app.handle_key_for_test(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
            terminal.draw(|frame| app.draw(frame)).unwrap();
            app.reconcile_diff_scroll_after_draw();
            assert!(
                app.diff_scroll() >= prev_scroll,
                "scroll snapped backwards from {prev_scroll} to {}",
                app.diff_scroll()
            );
            assert_eq!(app.pr_panel_total_lines(), initial_total);
            prev_scroll = app.diff_scroll();
        }
        assert_eq!(app.diff_scroll(), expected_max_scroll);
        let rows = buffer_rows(&terminal);
        assert!(
            rows.iter().any(|row| row.contains("row-14")),
            "expected last table row to be visible at bottom:\n{}",
            rows.join("\n")
        );

        // Jumping directly to top then bottom with G must also stay at the bottom.
        app.handle_key_for_test(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        assert_eq!(app.diff_scroll(), 0);

        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        assert_eq!(
            app.diff_scroll(),
            expected_max_scroll,
            "G snapped back to scroll {}",
            app.diff_scroll()
        );
        assert_eq!(app.pr_panel_total_lines(), initial_total);
        let rows = buffer_rows(&terminal);
        assert!(
            rows.iter().any(|row| row.contains("row-14")),
            "expected last table row after G:\n{}",
            rows.join("\n")
        );
    }

    #[test]
    fn large_image_table_in_description_keeps_scroll_at_bottom_after_resize() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let (mut app, _) = build_large_image_table_app(15);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        let bottom_scroll = app.diff_scroll();
        assert!(bottom_scroll > 100, "got {bottom_scroll}");

        // Resize to a different width while scrolled to the bottom of the image table.
        let mut resized = Terminal::new(TestBackend::new(86, 30)).unwrap();
        resized.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();

        assert!(
            app.diff_scroll() > 100,
            "resize snapped scroll back to {}",
            app.diff_scroll()
        );
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        resized.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        assert!(
            app.diff_scroll() > 100,
            "G after resize snapped scroll back to {}",
            app.diff_scroll()
        );
        let rows = buffer_rows(&resized);
        assert!(
            rows.iter().any(|row| row.contains("row-14")),
            "expected last table row after resize:\n{}",
            rows.join("\n")
        );
    }

    #[test]
    fn markdown_may_exceed_line_estimate_detects_tables_media_and_snippets() {
        assert!(markdown_may_exceed_line_estimate(
            "![img](https://example.com/a.png)"
        ));
        assert!(markdown_may_exceed_line_estimate(
            "| a | b |\n| --- | --- |"
        ));
        assert!(markdown_may_exceed_line_estimate("<IMG src=\"a.png\" />"));
        assert!(markdown_may_exceed_line_estimate(
            "<TABLE><tr><td>x</td></tr></TABLE>"
        ));
        assert!(markdown_may_exceed_line_estimate(
            "<video src=\"demo.mp4\"></video>"
        ));
        assert!(markdown_may_exceed_line_estimate(
            "https://github.com/owner/repo/blob/abc/src/lib.rs#L1-L20"
        ));
        assert!(!markdown_may_exceed_line_estimate(
            "Plain paragraph with **bold** text and [a link](https://example.com)."
        ));
    }

    #[test]
    fn large_image_table_preserves_scroll_on_initial_draw_when_already_scrolled() {
        use ratatui::{Terminal, backend::TestBackend};

        let (mut app, _) = build_large_image_table_app(15);
        app.set_diff_scroll_for_test(110);
        app.set_diff_cursor_for_test(120);

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();

        assert_eq!(
            app.diff_scroll(),
            110,
            "initial draw at restored scroll snapped back to {}",
            app.diff_scroll()
        );
        assert!(app.pr_panel_total_lines() > 130);
    }

    #[test]
    fn activity_comment_with_large_image_table_keeps_measured_height_when_scrolled_past() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let (mut app, table_body) = build_large_image_table_app(15);
        let trailing_body = (0..60)
            .map(|i| format!("trailing-line-{i}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        app.set_pr_panel_view_for_test(crate::types::PrPanelView::Activity);
        app.set_timeline_for_test(vec![
            crate::types::TimelineEntry::IssueComment {
                id: Some(1),
                author: "alice".into(),
                body: table_body,
                created_at: "2026-01-01T00:00:00Z".into(),
                reactions: HashMap::new(),
                is_minimized: false,
            },
            crate::types::TimelineEntry::IssueComment {
                id: Some(2),
                author: "bob".into(),
                body: trailing_body,
                created_at: "2026-01-01T00:01:00Z".into(),
                reactions: HashMap::new(),
                is_minimized: false,
            },
        ]);

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();

        // Scroll past the table comment into the trailing comment.
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        let total_at_bottom = app.pr_panel_total_lines();

        // Draw again at the bottom when the first comment is now far above the viewport:
        // its measured height must remain intact so the trailing comment does not jump up.
        terminal.draw(|frame| app.draw(frame)).unwrap();
        app.reconcile_diff_scroll_after_draw();
        assert_eq!(app.pr_panel_total_lines(), total_at_bottom);
        assert!(app.diff_scroll() > 150, "got {}", app.diff_scroll());
        let rows = buffer_rows(&terminal);
        assert!(
            rows.iter().any(|row| row.contains("trailing-line-59")),
            "expected final trailing comment line:\n{}",
            rows.join("\n")
        );
    }
}
