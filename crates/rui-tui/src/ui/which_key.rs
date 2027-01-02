use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph},
};

use crate::app::{App, KeymapContext, PendingPrefix, prefix_key, prefix_label};
use crate::types::{
    AttentionFilter, CiState, DensityMode, DiffFilter, DiffViewMode, DraftFilter, PrOwnerKind,
    PrPanelView, Screen,
};
use crate::ui::theme;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WhichKeyEntry {
    pub(crate) keys: &'static str,
    pub(crate) desc: &'static str,
    pub(crate) detail: Option<String>,
    pub(crate) accent: Color,
}

fn on_off(active: bool) -> String {
    if active {
        "on".to_string()
    } else {
        "off".to_string()
    }
}

fn owner_filter_summary(app: &App) -> (String, Color) {
    let filter = app.pr_owner_filter();
    if filter.is_all() {
        return ("all".to_string(), theme::text_muted());
    }
    let parts: Vec<&str> = [
        (PrOwnerKind::Requested, "req"),
        (PrOwnerKind::Mine, "mine"),
        (PrOwnerKind::Involved, "inv"),
        (PrOwnerKind::Other, "other"),
    ]
    .into_iter()
    .filter_map(|(kind, label)| filter.0.contains(&kind).then_some(label))
    .collect();
    (parts.join(","), theme::cyan())
}

fn ci_filter_summary(app: &App) -> (String, Color) {
    let filter = app.ci_filter();
    if filter.is_all() {
        return ("all".to_string(), theme::text_muted());
    }
    let mut parts = Vec::new();
    if filter.contains(CiState::Passed) {
        parts.push(super::icons::ci_filter_chip_icon(CiState::Passed));
    }
    if filter.contains(CiState::Failed) {
        parts.push(super::icons::ci_filter_chip_icon(CiState::Failed));
    }
    if filter.contains(CiState::Pending) {
        parts.push(super::icons::ci_filter_chip_icon(CiState::Pending));
    }
    (parts.join(","), theme::yellow())
}

fn entry_detail_and_accent(
    app: &App,
    prefix: PendingPrefix,
    keys: &str,
) -> (Option<String>, Color) {
    let context = app.keymap_context();
    match (context, prefix, keys) {
        // List filter state badges
        (KeymapContext::List, PendingPrefix::Filter, "a") => {
            let f = app.attention_filter();
            let color = if f == AttentionFilter::All {
                theme::text_muted()
            } else {
                theme::yellow()
            };
            (Some(f.label().to_lowercase()), color)
        }
        (KeymapContext::List, PendingPrefix::Filter, "d") => {
            let (label, color) = match app.draft_filter() {
                DraftFilter::All => ("all", theme::text_muted()),
                DraftFilter::Open => ("open", theme::green()),
                DraftFilter::Draft => ("draft", theme::yellow()),
            };
            (Some(label.to_string()), color)
        }
        (KeymapContext::List, PendingPrefix::Filter, "o") => {
            let (label, color) = owner_filter_summary(app);
            (Some(label), color)
        }
        (KeymapContext::List, PendingPrefix::Filter, "h") => {
            let active = app.show_pr_history();
            (
                Some(on_off(active)),
                if active {
                    theme::magenta()
                } else {
                    theme::text_muted()
                },
            )
        }
        (KeymapContext::List, PendingPrefix::Filter, "c") => {
            let (label, color) = ci_filter_summary(app);
            (Some(label), color)
        }
        (KeymapContext::List, PendingPrefix::Filter, "m") => {
            let active = app.hide_muted();
            (
                Some(on_off(active)),
                if active {
                    theme::cyan()
                } else {
                    theme::yellow()
                },
            )
        }
        (KeymapContext::List, PendingPrefix::Filter, "s/S") => (
            Some(format!(
                "{}{}",
                app.sort_key().label(),
                app.sort_dir().icon()
            )),
            theme::text_muted(),
        ),

        // Review filter state badges
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "v",
        ) => {
            let active = app.hide_viewed();
            (
                Some(on_off(active)),
                if active {
                    theme::yellow()
                } else {
                    theme::text_muted()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "g",
        ) => {
            let active = app.hide_generated();
            (
                Some(on_off(active)),
                if active {
                    theme::cyan()
                } else {
                    theme::yellow()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "t",
        ) => {
            let f = app.diff_filter();
            (
                Some(f.label().to_string()),
                if f == DiffFilter::All {
                    theme::text_muted()
                } else {
                    theme::blue()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "l",
        ) => match app.language_filter() {
            Some(lang) => (Some(lang.to_string()), theme::blue()),
            None => (Some("all".to_string()), theme::text_muted()),
        },
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "s/S",
        ) => (
            Some(format!(
                "{}{}",
                app.file_sort_key().label(),
                app.file_sort_dir().icon()
            )),
            theme::text_muted(),
        ),
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "c",
        ) => {
            let active = app.show_line_comments();
            (
                Some(on_off(active)),
                if active {
                    theme::yellow()
                } else {
                    theme::text_muted()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "r",
        ) => {
            let active = app.hide_resolved_comments();
            (
                Some(on_off(active)),
                if active {
                    theme::cyan()
                } else {
                    theme::yellow()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "w",
        ) => {
            let active = app.diff_ignore_whitespace();
            (
                Some(on_off(active)),
                if active {
                    theme::cyan()
                } else {
                    theme::yellow()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "W",
        ) => {
            let active = app.show_whitespace();
            (
                Some(on_off(active)),
                if active {
                    theme::yellow()
                } else {
                    theme::text_muted()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "p",
        ) => {
            let sbs = app.diff_view_mode() == DiffViewMode::SideBySide;
            (
                Some(if sbs { "split" } else { "unified" }.to_string()),
                if sbs {
                    theme::cyan()
                } else {
                    theme::text_muted()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "b",
        ) => {
            let label = match app.local_diff_mode() {
                crate::local::LocalDiffMode::MainBranch => "base",
                crate::local::LocalDiffMode::Uncommitted => "uncommitted",
            };
            (Some(label.to_string()), theme::cyan())
        }

        // Fold state badges
        (KeymapContext::ReviewDiffContent, PendingPrefix::Fold, "a") => {
            let active = app.adaptive_context();
            (
                Some(on_off(active)),
                if active {
                    theme::cyan()
                } else {
                    theme::text_muted()
                },
            )
        }
        (KeymapContext::ReviewDiffContent, PendingPrefix::Fold, "s") => {
            let signal = app.density_mode() == DensityMode::Signal;
            (
                Some(on_off(signal)),
                if signal {
                    theme::cyan()
                } else {
                    theme::text_muted()
                },
            )
        }

        // Filter state badge for file list view mode
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::Filter,
            "f",
        ) => (
            Some(app.file_list_view_mode().label().to_string()),
            theme::cyan(),
        ),

        // View state badges
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::View,
            "i",
        ) => {
            let open = app.pr_panel_view() != PrPanelView::None;
            (
                Some(on_off(open)),
                if open {
                    theme::cyan()
                } else {
                    theme::text_muted()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::View,
            "m",
        ) => {
            let active = app.markdown_preview_open() || app.description_source_visible();
            (
                Some(on_off(active)),
                if active {
                    theme::cyan()
                } else {
                    theme::text_muted()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::View,
            "w",
        ) => {
            let active = app.diff_wrap_lines();
            (
                Some(on_off(active)),
                if active {
                    theme::cyan()
                } else {
                    theme::text_muted()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::View,
            "r",
        ) => {
            let mode = app.side_ribbon_mode();
            (
                Some(mode.label().to_string()),
                if mode == crate::ui::review_view::SideRibbonMode::Classic {
                    theme::text_muted()
                } else {
                    theme::cyan()
                },
            )
        }
        (
            KeymapContext::ReviewFileList | KeymapContext::ReviewDiffContent,
            PendingPrefix::View,
            "x",
        ) => {
            let raw = app.lockfile_raw_mode();
            (
                Some(if raw { "raw" } else { "smart" }.to_string()),
                if raw { theme::yellow() } else { theme::cyan() },
            )
        }

        // Default semantic accents by prefix
        (_, PendingPrefix::View, "c" | "t" | "l") => (None, theme::yellow()),
        (_, PendingPrefix::View, _) => (None, theme::cyan()),
        (_, PendingPrefix::Agent, _) => (None, theme::magenta()),
        (_, PendingPrefix::Jump, "f" | "F" | "t") => (None, theme::green()),
        (_, PendingPrefix::Jump, _) => (None, theme::cyan()),
        (_, PendingPrefix::Yank, _) => (None, theme::cyan()),
        (_, PendingPrefix::Fold, _) => (None, theme::cyan()),
        (_, PendingPrefix::Filter, _) => (None, theme::cyan()),
    }
}

pub(crate) fn which_key_entries(app: &App, prefix: PendingPrefix) -> Vec<WhichKeyEntry> {
    if prefix == PendingPrefix::Yank {
        if app.comment_list_open() {
            return vec![
                WhichKeyEntry {
                    keys: "y",
                    desc: "comment",
                    detail: None,
                    accent: theme::cyan(),
                },
                WhichKeyEntry {
                    keys: "g",
                    desc: "permalink",
                    detail: None,
                    accent: theme::cyan(),
                },
            ];
        }
        if app.commit_selector_open() || app.line_commit_popup_open() {
            return vec![
                WhichKeyEntry {
                    keys: "y",
                    desc: "SHA",
                    detail: None,
                    accent: theme::cyan(),
                },
                WhichKeyEntry {
                    keys: "g",
                    desc: "permalink",
                    detail: None,
                    accent: theme::cyan(),
                },
            ];
        }
    }

    app.available_prefix_hints(prefix)
        .into_iter()
        .map(|hint| {
            let (detail, detail_color) = entry_detail_and_accent(app, prefix, hint.keys);
            let accent = if detail_color == theme::text_muted() {
                theme::cyan()
            } else {
                detail_color
            };
            WhichKeyEntry {
                keys: hint.keys,
                desc: hint.desc,
                detail,
                accent,
            }
        })
        .collect()
}

pub(crate) fn which_key_columns(width: u16, entry_count: usize) -> usize {
    if width >= 104 && entry_count >= 5 {
        3
    } else if width >= 66 && entry_count >= 2 {
        2
    } else {
        1
    }
}

fn should_render_which_key(app: &App) -> bool {
    if app.visible_pending_prefix().is_none() {
        return false;
    }
    if app.help_open()
        || app.task_log_open()
        || app.agent_messages_open()
        || app.error_message().is_some()
        || app.blocking_operation().is_some()
    {
        return false;
    }
    true
}

fn which_key_rect(area: Rect, popup_width: u16, popup_height: u16) -> Rect {
    let x = area.x + (area.width.saturating_sub(popup_width)) / 2;
    // Anchor inside the main panel, one row above its bottom border (area.bottom() - 2)
    // and the footer line (area.bottom() - 1) so the two bottom borders do not overlap.
    let y = area
        .bottom()
        .saturating_sub(popup_height + 2)
        .max(area.y + 1);
    Rect::new(x, y, popup_width, popup_height).intersection(area)
}

pub(crate) fn agent_panel_which_key_entries(focused: bool, fullscreen: bool) -> Vec<WhichKeyEntry> {
    vec![
        WhichKeyEntry {
            keys: "f",
            desc: if focused {
                "back to rui"
            } else {
                "focus agent"
            },
            detail: None,
            accent: theme::cyan(),
        },
        WhichKeyEntry {
            keys: "h",
            desc: "hide",
            detail: None,
            accent: theme::cyan(),
        },
        WhichKeyEntry {
            keys: "z",
            desc: if fullscreen { "split" } else { "full" },
            detail: None,
            accent: theme::cyan(),
        },
        WhichKeyEntry {
            keys: "a",
            desc: "switch",
            detail: None,
            accent: theme::magenta(),
        },
        WhichKeyEntry {
            keys: "r",
            desc: "repo",
            detail: None,
            accent: theme::magenta(),
        },
        WhichKeyEntry {
            keys: "l",
            desc: "list",
            detail: None,
            accent: theme::magenta(),
        },
        WhichKeyEntry {
            keys: "]",
            desc: "send Ctrl-]",
            detail: None,
            accent: theme::cyan(),
        },
    ]
}

/// Renders a kura-style compact, bottom-anchored rounded which-key overlay
/// while a two-stroke prefix (`f`, `g`, `z`, `y`) is active.
pub(crate) fn draw(frame: &mut Frame, app: &App) {
    if !should_render_which_key(app) {
        return;
    }
    let Some(prefix) = app.visible_pending_prefix() else {
        return;
    };
    let entries = which_key_entries(app, prefix);
    if entries.is_empty() {
        return;
    }

    let area = app.content_area(frame.area());
    let title = match app.screen() {
        Screen::Review(idx) => {
            if let Some(pr) = app.pull_requests().get(*idx) {
                format!(
                    " {} · {} — #{} ",
                    prefix_key(prefix),
                    prefix_label(prefix),
                    pr.number
                )
            } else {
                format!(" {} · {} ", prefix_key(prefix), prefix_label(prefix))
            }
        }
        Screen::List => format!(" {} · {} ", prefix_key(prefix), prefix_label(prefix)),
    };

    render_which_key_panel(frame, app, area, &title, &entries, true);
}

/// Renders the shared which-key overlay inside the agent terminal panel while
/// the `Ctrl-]` panel prefix is active.
pub(crate) fn draw_agent_panel(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    focused: bool,
    fullscreen: bool,
) -> bool {
    let entries = agent_panel_which_key_entries(focused, fullscreen);
    render_which_key_panel(frame, app, area, " Ctrl-] · Panel ", &entries, false)
}

fn render_which_key_panel(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    title: &str,
    entries: &[WhichKeyEntry],
    show_help_hint: bool,
) -> bool {
    if entries.is_empty() || area.width < 24 || area.height < 7 {
        return false;
    }

    let cols = which_key_columns(area.width, entries.len());
    let rows = entries.len().div_ceil(cols);
    let margin = if area.width >= 34 { 6 } else { 2 };
    let popup_width = area
        .width
        .saturating_sub(margin)
        .clamp(20, 114)
        .min(area.width);
    // 2 border rows + grid rows + 1 hint row + 1 gap
    let max_h = area.height.saturating_sub(4);
    let popup_height = ((rows as u16) + 4).min(max_h);
    if popup_height < 4 {
        return false;
    }
    let rect = which_key_rect(area, popup_width, popup_height);
    if rect.height < 4 || rect.width < 12 {
        return false;
    }

    frame.render_widget(Clear, rect);

    let block = Block::default()
        .title(Line::from(Span::styled(
            title.to_string(),
            Style::default()
                .fg(theme::cyan())
                .add_modifier(Modifier::BOLD),
        )))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::cyan()))
        .padding(Padding::horizontal(2));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.height < 2 || inner.width < 10 {
        return false;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    let visible_rows = usize::from(chunks[0].height);
    let col_constraints: Vec<Constraint> = (0..cols).map(|_| Constraint::Fill(1)).collect();
    let col_areas = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(2)
        .constraints(col_constraints)
        .split(chunks[0]);

    let key_col_w = entries
        .iter()
        .map(|e| e.keys.len())
        .max()
        .unwrap_or(1)
        .clamp(1, 3);

    for (col_idx, col_area) in col_areas.iter().enumerate() {
        let mut lines = Vec::new();
        for row_idx in 0..rows.min(visible_rows) {
            let entry_idx = col_idx * rows + row_idx;
            let Some(entry) = entries.get(entry_idx) else {
                break;
            };
            let key_text = format!("{:<width$}", entry.keys, width = key_col_w);
            let mut spans = vec![
                Span::styled(
                    key_text,
                    Style::default()
                        .fg(entry.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" → ", theme::muted()),
                Span::styled(entry.desc, Style::default().fg(theme::white())),
            ];
            if let Some(detail) = &entry.detail {
                let detail_color = if detail == "off" || detail == "all" {
                    theme::text_muted()
                } else {
                    entry.accent
                };
                spans.push(Span::styled(
                    format!("  [{detail}]"),
                    Style::default().fg(detail_color),
                ));
            }
            if let Some(code) = crate::ui::hint_click_key(entry.keys) {
                app.register_click_region(
                    Rect::new(col_area.x, col_area.y + row_idx as u16, col_area.width, 1),
                    crate::app::screen_links::ClickTarget::Key(code),
                );
            }
            lines.push(Line::from(spans));
        }
        frame.render_widget(Paragraph::new(lines), *col_area);
    }

    let mut hint_spans = vec![
        Span::styled(
            "Esc",
            Style::default()
                .fg(theme::white())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            if show_help_hint {
                " cancel   "
            } else {
                " cancel"
            },
            theme::muted(),
        ),
    ];
    if show_help_hint {
        hint_spans.push(Span::styled(
            "?",
            Style::default()
                .fg(theme::white())
                .add_modifier(Modifier::BOLD),
        ));
        hint_spans.push(Span::styled(" help", theme::muted()));
    }
    frame.render_widget(Paragraph::new(Line::from(hint_spans)), chunks[1]);
    if chunks[1].width >= 10 {
        app.register_click_region(
            Rect::new(chunks[1].x, chunks[1].y, 10.min(chunks[1].width), 1),
            crate::app::screen_links::ClickTarget::Key(crossterm::event::KeyCode::Esc),
        );
    }
    if show_help_hint && chunks[1].width > 13 {
        app.register_click_region(
            Rect::new(
                chunks[1].x + 13,
                chunks[1].y,
                6.min(chunks[1].width.saturating_sub(13)),
                1,
            ),
            crate::app::screen_links::ClickTarget::Key(crossterm::event::KeyCode::Char('?')),
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::LocalRepo;
    use crate::types::DiffFocus;
    use ratatui::{Terminal, backend::TestBackend};

    fn test_app() -> App {
        App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    #[test]
    fn which_key_columns_scales_with_width_and_entry_count() {
        assert_eq!(which_key_columns(120, 7), 3);
        assert_eq!(which_key_columns(120, 4), 2);
        assert_eq!(which_key_columns(80, 7), 2);
        assert_eq!(which_key_columns(50, 7), 1);
        assert_eq!(which_key_columns(120, 1), 1);
    }

    #[test]
    fn list_filter_which_key_entries_include_live_state_details() {
        let app = test_app();
        let entries = which_key_entries(&app, PendingPrefix::Filter);
        let owner = entries.iter().find(|e| e.keys == "o").unwrap();
        assert!(owner.detail.is_some());
        let sort = entries.iter().find(|e| e.keys == "s/S").unwrap();
        assert!(sort.detail.as_deref().unwrap().contains("updated"));
    }

    #[test]
    fn review_filter_which_key_entries_include_toggle_states() {
        let mut app = test_app();
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        let entries = which_key_entries(&app, PendingPrefix::Filter);
        assert!(entries.iter().any(|e| e.keys == "p" && e.detail.is_some()));
        assert!(entries.iter().any(|e| e.keys == "w" && e.detail.is_some()));
    }

    #[test]
    fn review_view_and_filter_which_key_entries_cover_views_and_file_list_mode() {
        let mut app = test_app();
        for focus in [DiffFocus::FileList, DiffFocus::DiffContent] {
            app.set_review_screen_for_test(focus);
            let filter_entries = which_key_entries(&app, PendingPrefix::Filter);
            let list_mode = filter_entries.iter().find(|e| e.keys == "f").unwrap();
            assert_eq!(list_mode.detail.as_deref(), Some("categories"));

            let entries = which_key_entries(&app, PendingPrefix::View);
            let keys: Vec<_> = entries.iter().map(|e| e.keys).collect();
            assert_eq!(keys, ["i", "c", "t", "l", "m", "w", "r", "x"]);
            assert!(entries.iter().any(|e| e.keys == "i" && e.detail.is_some()));
            assert!(entries.iter().any(|e| e.keys == "m" && e.detail.is_some()));
            assert!(entries.iter().any(|e| e.keys == "w" && e.detail.is_some()));
            assert!(entries.iter().any(|e| e.keys == "r" && e.detail.is_some()));
            assert!(entries.iter().any(|e| e.keys == "x" && e.detail.is_some()));
        }
    }

    #[test]
    fn comment_list_yank_which_key_lists_comment_and_permalink() {
        let mut app = test_app();
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('t'),
            crossterm::event::KeyModifiers::NONE,
        ));

        let entries = which_key_entries(&app, PendingPrefix::Yank);
        let keys: Vec<_> = entries.iter().map(|e| e.keys).collect();
        assert_eq!(keys, ["y", "g"]);
    }

    #[test]
    fn which_key_overlay_stays_hidden_until_delay_elapses() {
        let mut app = test_app();
        app.start_prefix(PendingPrefix::Jump);
        let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!rendered.contains("g · Go"));
        assert!(!rendered.contains("Esc cancel"));

        app.reveal_pending_prefix_now();
        terminal.draw(|frame| draw(frame, &app)).unwrap();

        let revealed: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(revealed.contains("g · Go"));
        assert!(revealed.contains("Esc cancel"));
    }

    #[test]
    fn which_key_overlay_renders_rounded_panel_with_entries_and_hint() {
        let mut app = test_app();
        app.start_prefix(PendingPrefix::Filter);
        app.reveal_pending_prefix_now();
        let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("╭"));
        assert!(rendered.contains("f · Filter"));
        assert!(rendered.contains("owner"));
        assert!(rendered.contains("Esc cancel"));
    }

    #[test]
    fn which_key_overlay_sits_above_the_outer_panel_bottom_border() {
        let area = Rect::new(0, 0, 110, 24);
        let rect = which_key_rect(area, 104, 7);
        // Footer is at row 23 (bottom - 1), outer panel bottom border is at row 22 (bottom - 2).
        assert_eq!(rect.bottom(), area.bottom() - 2);
        assert_eq!(rect.y, 15);
    }

    #[test]
    fn which_key_overlay_survives_tiny_terminals_without_panicking() {
        let mut app = test_app();
        app.start_prefix(PendingPrefix::Jump);
        app.reveal_pending_prefix_now();
        for (w, h) in [(20, 5), (32, 8), (60, 10)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| draw(frame, &app)).unwrap();
        }
    }
}
