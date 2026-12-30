use super::*;

pub(in super::super) fn draw_conversation(
    frame: &mut Frame,
    app: &App,
    area: ratatui::layout::Rect,
) {
    super::markdown::set_mermaid_width(area.width);
    let focused = app.diff_focus() == DiffFocus::DiffContent && !app.agent_terminal_focused();
    let border_style = review_border(focused);

    let timeline = app.timeline();
    let entry_count = timeline.len();
    let (title, show_overview, show_activity) = match app.pr_panel_view() {
        crate::types::PrPanelView::Conversation if app.description_source_visible() => {
            (" Overview · Markdown source ".to_string(), true, false)
        }
        crate::types::PrPanelView::Conversation => (" Overview ".to_string(), true, false),
        crate::types::PrPanelView::Activity => (format!(" Activity ({entry_count}) "), false, true),
        crate::types::PrPanelView::None => return,
    };
    let show_checks = false;
    let footer = if show_overview {
        let hint = if app.description_source_visible() {
            crate::ui::popup::popup_help(&[("vm", "rendered Description")])
        } else {
            crate::ui::popup::popup_help(&[("vm", "Markdown source")])
        };
        Some(crate::ui::popup::popup_help_line(&hint))
    } else {
        None
    };

    let search_active = app.is_diff_search_editing() || !app.diff_search_query().is_empty();
    let panel = super::panel::ReviewPanel {
        title: Some(Line::from(title)),
        footer,
        border_style,
        header: None,
        subheader: None,
        search: search_active.then(|| super::helpers::diff_search_line(app)),
    }
    .render(frame, area);
    let inner = panel.inner;
    let content_area = panel.content;

    app.clear_markdown_details_rows();
    let mut items: Vec<ConversationRow> = Vec::new();
    let mut quote_map: Vec<Option<(String, String)>> = Vec::new();
    let mut reply_map: Vec<Option<u64>> = Vec::new();
    let mut media_map: Vec<Option<String>> = Vec::new();
    let mut reaction_map: Vec<Option<ReactionTarget>> = Vec::new();
    let mut jump_map: Vec<Option<crate::app::ConversationJumpTarget>> = Vec::new();
    let body_max_w = inner.width.saturating_sub(4) as usize;
    let visible_scroll = app.diff_scroll();
    let visible_height = content_area.height as usize;
    let image_viewport_top = visible_scroll.saturating_sub(visible_height);
    let image_viewport_bottom = visible_scroll.saturating_add(visible_height.saturating_mul(2));
    let markdown_lazy_render = app.markdown_lazy_render() && !search_active;
    let diff_files = app.diff_files();

    // Track image positions: (item_index, url) for overlay rendering
    let mut image_positions: Vec<ImagePlacement> = Vec::new();

    // Helper: push content blocks into items, tracking images
    let push_content_blocks = |blocks: Vec<ContentBlock>,
                               items: &mut Vec<ConversationRow>,
                               image_positions: &mut Vec<ImagePlacement>,
                               media_map: &mut Vec<Option<String>>,
                               max_w: usize,
                               prefix: Option<Span<'static>>,
                               style: Option<Style>,
                               app: &App| {
        for block in blocks {
            match block {
                ContentBlock::Text(line) => {
                    let prefix_width = prefix.as_ref().map(|p| p.width()).unwrap_or(0);
                    let content_width = max_w.saturating_sub(prefix_width).max(1);
                    let wrapped_lines = if is_rendered_table_line(&line) {
                        vec![line]
                    } else {
                        wrap_line(line, content_width)
                    };
                    for wrapped in wrapped_lines {
                        let wrapped = if let Some(ref pfx) = prefix {
                            let mut spans = vec![pfx.clone()];
                            spans.extend(wrapped.spans);
                            Line::from(spans)
                        } else {
                            wrapped
                        };
                        let item = ConversationRow::new(wrapped);
                        items.push(if let Some(s) = style {
                            item.style(s)
                        } else {
                            item
                        });
                        media_map.push(None);
                    }
                }
                ContentBlock::Table(table) => {
                    let prefix_width = prefix.as_ref().map_or(0, |p| p.width());
                    let start = items.len();
                    let layout = super::table_images::layout_table_in_viewport(
                        &table,
                        max_w.saturating_sub(prefix_width).max(1),
                        app,
                        Some((start, image_viewport_top, image_viewport_bottom)),
                    );
                    let mut row_media = vec![None; layout.lines.len()];
                    for image in &layout.images {
                        for row in row_media.iter_mut().skip(image.row).take(image.height) {
                            if row.is_none() {
                                *row = Some(image.url.clone());
                            }
                        }
                    }
                    for line in layout.lines {
                        let mut spans = prefix.iter().cloned().collect::<Vec<_>>();
                        spans.extend(line.spans);
                        let item = ConversationRow::new(Line::from(spans));
                        items.push(if let Some(s) = style {
                            item.style(s)
                        } else {
                            item
                        });
                    }
                    media_map.extend(row_media);
                    image_positions.extend(layout.images.into_iter().map(|mut image| {
                        image.row += start;
                        image.column += prefix_width;
                        image
                    }));
                }
                ContentBlock::Image { url, alt } => {
                    let row_start = items.len();
                    let near_viewport = row_start.saturating_add(IMAGE_HEIGHT as usize)
                        >= image_viewport_top
                        && row_start <= image_viewport_bottom;
                    app.request_image_fetch_for_viewport(&url, near_viewport);
                    let picker = app.image_picker_ref();
                    let mut cache = app.image_cache().borrow_mut();
                    let (is_loaded, is_video, slot_rows, placeholder) = match cache.get_mut(&url) {
                        Some(state) if matches!(&*state, ImageState::Loaded(_)) => {
                            app.protect_image_for_frame(&url);
                            let slot_rows =
                                image_slot_rows_for_state(Some(state), content_area.width, picker);
                            (true, false, slot_rows, String::new())
                        }
                        Some(state) => {
                            let is_video = matches!(&*state, ImageState::Video);
                            let slot_rows = image_slot_rows(Some(&*state));
                            let placeholder = match &*state {
                                ImageState::Loading { .. } => {
                                    format!(
                                        "{}{}",
                                        crate::ui::icons::image_marker(),
                                        if alt.is_empty() { "image" } else { &alt }
                                    )
                                }
                                ImageState::Loaded(_) => String::new(),
                                ImageState::Video => {
                                    let label = if alt.is_empty() { "video" } else { &alt };
                                    format!("{}{label}", crate::ui::icons::video_marker())
                                }
                                ImageState::Failed { .. } => {
                                    format!(
                                        "{}[{}]",
                                        crate::ui::icons::image_marker(),
                                        if alt.is_empty() { "image" } else { &alt }
                                    )
                                }
                            };
                            (false, is_video, slot_rows, placeholder)
                        }
                        None => (
                            false,
                            false,
                            1,
                            format!("{}{alt}", crate::ui::icons::image_marker()),
                        ),
                    };
                    drop(cache);
                    if is_video {
                        let lines = [
                            placeholder,
                            format!("   {url}"),
                            "   Enter: open".to_string(),
                            String::new(),
                        ];
                        for (idx, text) in lines.into_iter().enumerate() {
                            let line = if text.is_empty() {
                                Line::from("")
                            } else {
                                Line::from(Span::styled(
                                    text,
                                    Style::default().fg(crate::ui::theme::palette().media_link_fg),
                                ))
                            };
                            items.push(ConversationRow::new(line));
                            media_map.push(Some(url.clone()));
                            if idx + 1 >= VIDEO_HEIGHT as usize {
                                break;
                            }
                        }
                    } else {
                        let start_idx = items.len();
                        let height = slot_rows;
                        for i in 0..height {
                            let line = if i == 0 && !is_loaded {
                                Line::from(Span::styled(
                                    placeholder.clone(),
                                    Style::default().fg(crate::ui::theme::dark_gray()),
                                ))
                            } else {
                                Line::from("")
                            };
                            items.push(ConversationRow::new(line));
                            media_map.push(Some(url.clone()));
                        }
                        if is_loaded {
                            image_positions.push(ImagePlacement {
                                row: start_idx,
                                column: 0,
                                width: content_area.width as usize,
                                height,
                                url,
                            });
                        }
                    }
                }
                ContentBlock::Video { url, alt } => {
                    let label = if alt.is_empty() { "video" } else { &alt };
                    let lines = [
                        format!("{}{label}", crate::ui::icons::video_marker()),
                        format!("   {url}"),
                        "   Enter: open".to_string(),
                        String::new(),
                    ];
                    for (idx, text) in lines.into_iter().enumerate() {
                        let line = if let Some(ref pfx) = prefix {
                            let mut spans = vec![pfx.clone()];
                            if !text.is_empty() {
                                spans.push(Span::styled(
                                    text,
                                    Style::default().fg(crate::ui::theme::palette().media_link_fg),
                                ));
                            }
                            Line::from(spans)
                        } else if text.is_empty() {
                            Line::from("")
                        } else {
                            Line::from(Span::styled(
                                text,
                                Style::default().fg(crate::ui::theme::palette().media_link_fg),
                            ))
                        };
                        let item = ConversationRow::new(line);
                        items.push(if let Some(s) = style {
                            item.style(s)
                        } else {
                            item
                        });
                        media_map.push(Some(url.clone()));
                        if idx + 1 >= VIDEO_HEIGHT as usize {
                            break;
                        }
                    }
                }
                ContentBlock::CodeSnippet {
                    url,
                    path,
                    start_line,
                    end_line,
                } => {
                    app.request_snippet_fetch(&url);
                    let cache = app.snippet_cache().borrow();
                    let state = cache.peek(&url);
                    let line_label = if let Some(end) = end_line {
                        format!("L{start_line}-L{end}")
                    } else {
                        format!("L{start_line}")
                    };
                    let header = format!("╭─ {path}#{line_label}");
                    let border_fg = crate::ui::theme::code_block_border_fg();
                    let border_style = Style::default().fg(border_fg);
                    items.push(ConversationRow::new(Line::from(Span::styled(
                        header,
                        border_style,
                    ))));
                    media_map.push(None);
                    match state {
                        Some(crate::app::SnippetState::Loading) => {
                            items.push(ConversationRow::new(Line::from(Span::styled(
                                "│",
                                border_style,
                            ))));
                            media_map.push(None);
                        }
                        Some(crate::app::SnippetState::Loaded(lines)) => {
                            for line in highlight_code_snippet_lines(
                                &path,
                                lines,
                                start_line,
                                end_line,
                                app.syntax_set(),
                                app.theme(),
                            ) {
                                for wrapped in wrap_line(line, max_w) {
                                    items.push(ConversationRow::new(wrapped));
                                    media_map.push(None);
                                }
                            }
                        }
                        Some(crate::app::SnippetState::Failed) => {
                            items.push(ConversationRow::new(Line::from(Span::styled(
                                "│ (failed to load)",
                                Style::default().fg(crate::ui::theme::dark_gray()),
                            ))));
                            media_map.push(None);
                        }
                        None => {
                            items.push(ConversationRow::new(Line::from(Span::styled(
                                "│ ...",
                                border_style,
                            ))));
                            media_map.push(None);
                        }
                    }
                    drop(cache);
                    items.push(ConversationRow::new(Line::from(Span::styled(
                        "╰───",
                        border_style,
                    ))));
                    media_map.push(None);
                }
                ContentBlock::Suggestion { lines } => {
                    let suggestion_bg = bg_added();
                    // Header
                    let header = Line::from(vec![
                        Span::styled(
                            format!("  {}", crate::ui::icons::suggestion_marker()),
                            Style::default().fg(crate::ui::theme::green()),
                        ),
                        Span::styled(
                            "Suggestion",
                            Style::default()
                                .fg(crate::ui::theme::green())
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]);
                    let header = if let Some(ref pfx) = prefix {
                        let mut spans = vec![pfx.clone()];
                        spans.extend(header.spans);
                        Line::from(spans)
                    } else {
                        header
                    };
                    items.push(ConversationRow::new(header));
                    media_map.push(None);

                    if lines.is_empty() {
                        let mut spans: Vec<Span<'static>> = Vec::new();
                        if let Some(ref pfx) = prefix {
                            spans.push(pfx.clone());
                        }
                        spans.push(Span::styled(
                            "  \u{258e}",
                            Style::default()
                                .fg(crate::ui::theme::green())
                                .bg(suggestion_bg),
                        ));
                        items.push(ConversationRow::new(Line::from(spans)));
                        media_map.push(None);
                    } else {
                        for line in &lines {
                            let mut spans: Vec<Span<'static>> = Vec::new();
                            if let Some(ref pfx) = prefix {
                                spans.push(pfx.clone());
                            }
                            spans.push(Span::styled(
                                "  \u{258e}",
                                Style::default()
                                    .fg(crate::ui::theme::green())
                                    .bg(suggestion_bg),
                            ));
                            spans.push(Span::styled(
                                format!("+ {line}"),
                                Style::default()
                                    .fg(crate::ui::theme::palette().suggestion_fg)
                                    .bg(suggestion_bg),
                            ));
                            items.push(ConversationRow::new(Line::from(spans)));
                            media_map.push(None);
                        }
                    }
                }
            }
        }
    };

    let push_markdown_blocks = |text: &str,
                                fg: Color,
                                bg: Option<Color>,
                                width: ConversationMarkdownWidth,
                                prefix: Option<Span<'static>>,
                                style: Option<Style>,
                                items: &mut Vec<ConversationRow>,
                                image_positions: &mut Vec<ImagePlacement>,
                                media_map: &mut Vec<Option<String>>,
                                app: &App| {
        let mut first_section = true;
        for section in app.markdown_sections(text) {
            if section.text.trim().is_empty() {
                continue;
            }
            if !std::mem::take(&mut first_section) {
                let line = Line::from(prefix.clone().into_iter().collect::<Vec<_>>());
                let item = ConversationRow::new(line);
                items.push(if let Some(s) = style {
                    item.style(s)
                } else {
                    item
                });
                media_map.push(None);
            }
            let text = section.text.as_str();
            let row_start = items.len();
            let prefix_width = prefix.as_ref().map(|p| p.width()).unwrap_or(0);
            let max_w = width.max_width(prefix_width);
            let content_width = conversation_markdown_content_width(max_w, prefix_width);
            let mermaid_width = u16::try_from(content_width).unwrap_or(u16::MAX);
            let measured = if markdown_lazy_render {
                app.measured_markdown_block_lines(text, content_width)
            } else {
                None
            };
            let last_measured = if markdown_lazy_render && measured.is_none() {
                app.last_measured_markdown_block_lines(text)
            } else {
                None
            };
            let estimated = if markdown_lazy_render {
                measured.unwrap_or_else(|| {
                    let base = super::markdown::with_mermaid_width(mermaid_width, || {
                        super::markdown::markdown_line_count(text, content_width)
                    });
                    last_measured.map_or(base, |prev| prev.max(base))
                })
            } else {
                0
            };
            let force_measure = markdown_lazy_render
                && measured.is_none()
                && last_measured.is_none()
                && markdown_block_starts_before_viewport_end(
                    row_start,
                    visible_scroll,
                    visible_height,
                )
                && markdown_may_exceed_line_estimate(text);
            if force_measure
                || should_render_markdown_block(
                    markdown_lazy_render,
                    row_start,
                    estimated,
                    visible_scroll,
                    visible_height,
                )
            {
                let blocks = conversation_markdown_blocks(
                    text,
                    fg,
                    bg,
                    app.comments_version(),
                    Some((app.syntax_set(), app.theme())),
                    width,
                    prefix_width,
                );
                push_content_blocks(
                    blocks,
                    items,
                    image_positions,
                    media_map,
                    max_w,
                    prefix.clone(),
                    style,
                    app,
                );
                app.record_markdown_block_lines(
                    text,
                    content_width,
                    items.len().saturating_sub(row_start),
                );
            } else {
                let placeholder_count = estimated.max(1);
                for _ in 0..placeholder_count {
                    let line = if let Some(ref pfx) = prefix {
                        Line::from(vec![pfx.clone()])
                    } else {
                        Line::from("")
                    };
                    let item = ConversationRow::new(line);
                    items.push(if let Some(s) = style {
                        item.style(s)
                    } else {
                        item
                    });
                    media_map.push(None);
                }
            }
            if let Some(key) = section.toggle {
                app.register_markdown_details_rows(row_start..items.len(), key);
            }
        }
    };

    // PR overview and description at the top (clean 1-space inset without double border bar)
    let overview_prefix = Span::raw(" ");
    let mut facet_clicks: Vec<FacetClickSpec> = Vec::new();
    if show_overview
        && let Screen::Review(idx) = app.screen()
        && let Some(pr) = app.pull_requests().get(*idx)
    {
        let overview_start = items.len();
        let meta_lines = conversation_overview_meta_lines(
            pr,
            &overview_prefix,
            !app.local_mode(),
            app.code_owner_groups(),
            (!app.local_mode()).then(|| app.spinner_frame()),
        );
        let (facet_lines, raw_facet_clicks) = conversation_overview_facet_rows(
            pr,
            &overview_prefix,
            body_max_w,
            &OverviewFacetContext {
                is_local: app.local_mode(),
                total_comments: app.total_comment_count(),
                comments_loading: app.is_comments_loading(),
                spinner: app.spinner_frame(),
                commit_count: app.pr_commits().len(),
            },
        );
        let change_rows = if app.is_diff_loading() {
            conversation_change_overview_loading_rows(&overview_prefix, app.spinner_frame())
        } else if !diff_files.is_empty() {
            let overview = app.review_overview();
            conversation_change_overview_rows(
                &overview,
                &overview_prefix,
                body_max_w,
                app.change_map_expanded(),
            )
        } else {
            Vec::new()
        };
        let has_meta = !meta_lines.is_empty() || !facet_lines.is_empty() || !change_rows.is_empty();
        let had_meta_lines = !meta_lines.is_empty() || !facet_lines.is_empty();
        for line in meta_lines {
            items.push(ConversationRow::new(line));
        }
        let facet_base_row = items.len();
        for line in facet_lines {
            items.push(ConversationRow::new(line));
        }
        facet_clicks.extend(
            raw_facet_clicks
                .into_iter()
                .map(|(rel_row, col, w, target)| (facet_base_row + rel_row, col, w, target)),
        );
        if had_meta_lines && !change_rows.is_empty() {
            items.push(ConversationRow::new(Line::raw("")));
        }
        jump_map.resize(items.len(), None);
        for row in change_rows {
            items.push(ConversationRow::new(row.line));
            jump_map.push(row.jump_target);
        }
        let has_summary = app.description_summary_output(pr).is_some();
        if let Some(summary) = app.description_summary_output(pr) {
            if has_meta {
                items.push(ConversationRow::new(Line::raw("")));
            }
            items.push(ConversationRow::new(conversation_section_header(
                &overview_prefix,
                "Summary",
                body_max_w,
            )));
            items.push(ConversationRow::new(Line::raw("")));
            match summary {
                None => items.push(ConversationRow::new(Line::from(vec![
                    overview_prefix.clone(),
                    Span::raw(format!("{} Summarizing Description", app.spinner_frame())),
                ]))),
                Some(Ok(text)) => push_markdown_blocks(
                    text,
                    fg_markdown_body(),
                    None,
                    ConversationMarkdownWidth::Description(body_max_w),
                    Some(overview_prefix.clone()),
                    None,
                    &mut items,
                    &mut image_positions,
                    &mut media_map,
                    app,
                ),
                Some(Err(error)) => items.push(ConversationRow::new(Line::from(vec![
                    overview_prefix.clone(),
                    Span::styled(error, Style::default().fg(crate::ui::theme::red())),
                ]))),
            }
            items.push(ConversationRow::new(Line::raw("")));
            let desc_title = if matches!(summary, Some(Ok(_))) {
                if app.description_body_visible(pr) {
                    format!(
                        "{} Description (zX: close)",
                        crate::ui::icons::group_chevron(false)
                    )
                } else {
                    format!(
                        "{} Description (zx: open)",
                        crate::ui::icons::group_chevron(true)
                    )
                }
            } else {
                "Description".to_string()
            };
            items.push(ConversationRow::new(conversation_section_header(
                &overview_prefix,
                &desc_title,
                body_max_w,
            )));
            if !pr.body.is_empty() && app.description_body_visible(pr) {
                items.push(ConversationRow::new(Line::raw("")));
            }
        }
        if !pr.body.is_empty() && app.description_body_visible(pr) {
            if has_meta && !has_summary {
                items.push(ConversationRow::new(Line::raw("")));
                items.push(ConversationRow::new(conversation_section_header(
                    &overview_prefix,
                    "Description",
                    body_max_w,
                )));
                items.push(ConversationRow::new(Line::raw("")));
            }
            if app.description_source_visible() {
                let max_width = description_markdown_width(body_max_w, overview_prefix.width());
                let content_width =
                    conversation_markdown_content_width(max_width, overview_prefix.width());
                for line in description_source_lines(&pr.body, content_width) {
                    let mut spans = vec![overview_prefix.clone()];
                    spans.extend(line.spans);
                    items.push(ConversationRow::new(Line::from(spans)));
                }
            } else {
                push_markdown_blocks(
                    &pr.body,
                    fg_markdown_body(),
                    None,
                    ConversationMarkdownWidth::Description(body_max_w),
                    Some(overview_prefix.clone()),
                    None,
                    &mut items,
                    &mut image_positions,
                    &mut media_map,
                    app,
                );
            }
        }
        for line in description_reaction_lines(
            &pr.reactions,
            &overview_prefix,
            items.len() > overview_start,
        ) {
            items.push(ConversationRow::new(line));
        }
    }

    let overview_reaction_target = if show_overview {
        match app.screen() {
            Screen::Review(idx) => app
                .pull_requests()
                .get(*idx)
                .map(|pr| ReactionTarget::PullRequest(pr.number)),
            _ => None,
        }
    } else {
        None
    };

    // Sync maps for description lines
    quote_map.resize(items.len(), None);
    reply_map.resize(items.len(), None);
    media_map.resize(items.len(), None);
    reaction_map.resize(items.len(), overview_reaction_target);

    // Timeline entries
    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));

    for entry in timeline.iter().filter(|_| show_activity) {
        match entry {
            TimelineEntry::CommitEvent {
                short_sha,
                author,
                message_headline,
                committed_at,
            } => {
                let dim = Style::default().fg(crate::ui::theme::dark_gray());
                let line = Line::from(vec![
                    Span::styled(format!("  {} ", crate::ui::icons::commit_symbol()), dim),
                    Span::styled(
                        format!("{author} pushed "),
                        Style::default().fg(crate::ui::theme::palette().detail_meta_fg),
                    ),
                    Span::styled(short_sha, Style::default().fg(crate::ui::theme::yellow())),
                    Span::styled(
                        format!(" {message_headline}"),
                        Style::default().fg(crate::ui::theme::palette().detail_meta_fg),
                    ),
                    Span::styled(format!("  {}", format_datetime(committed_at)), dim),
                ]);
                items.push(ConversationRow::new(line));
                items.push(ConversationRow::new(Line::from("")));
                quote_map.resize(items.len(), None);
                reply_map.resize(items.len(), None);
                media_map.resize(items.len(), None);
                reaction_map.resize(items.len(), None);
            }

            TimelineEntry::IssueComment {
                id,
                author,
                body,
                created_at,
                reactions,
                ..
            } => {
                let quote_val = Some((author.clone(), body.clone()));
                let reaction_target = id.map(crate::types::ReactionTarget::IssueComment);
                let header =
                    card_header(author, &format_datetime(created_at), inner.width as usize);
                items.push(
                    ConversationRow::new(header).style(Style::default().bg(bg_card_header())),
                );
                push_markdown_blocks(
                    body,
                    fg_comment_body(),
                    None,
                    ConversationMarkdownWidth::Available(body_max_w),
                    Some(bar.clone()),
                    None,
                    &mut items,
                    &mut image_positions,
                    &mut media_map,
                    app,
                );
                if let Some(line) = format_reactions(reactions) {
                    items.push(ConversationRow::new(
                        Line::from(vec![bar.clone(), Span::raw(" ")]).patch_style(Style::default()),
                    ));
                    items.push(ConversationRow::new(line));
                    media_map.resize(items.len(), None);
                }
                items.push(ConversationRow::new(Line::from("")));
                quote_map.resize(items.len(), quote_val);
                reply_map.resize(items.len(), None);
                media_map.resize(items.len(), None);
                reaction_map.resize(items.len(), reaction_target);
            }

            TimelineEntry::ReviewSummary {
                author,
                body,
                state,
                submitted_at,
                threads,
                ..
            } => {
                let (badge_icon, badge_label, badge_fg, badge_bg) = match state.as_str() {
                    "APPROVED" => (
                        crate::ui::icons::reviewer_state_symbol(
                            crate::types::ReviewerState::Approved,
                        ),
                        " approved ",
                        crate::ui::theme::green(),
                        Some(bg_added()),
                    ),
                    "CHANGES_REQUESTED" => (
                        crate::ui::icons::reviewer_state_symbol(
                            crate::types::ReviewerState::ChangesRequested,
                        ),
                        " changes requested ",
                        crate::ui::theme::red(),
                        Some(bg_removed()),
                    ),
                    "DISMISSED" => (
                        crate::ui::icons::reviewer_state_symbol(
                            crate::types::ReviewerState::Dismissed,
                        ),
                        " dismissed ",
                        crate::ui::theme::dark_gray(),
                        None,
                    ),
                    _ => (
                        crate::ui::icons::reviewer_state_symbol(
                            crate::types::ReviewerState::Commented,
                        ),
                        " review ",
                        crate::ui::theme::yellow(),
                        None,
                    ),
                };

                // Review header with badge
                let badge_style = if let Some(bg) = badge_bg {
                    Style::default().fg(badge_fg).bg(bg)
                } else {
                    Style::default().fg(badge_fg)
                };
                let mut header_spans = vec![
                    Span::styled(
                        format!("  {} ", crate::ui::icons::review_summary_symbol()),
                        Style::default().fg(badge_fg),
                    ),
                    Span::styled(
                        format!("@{author}"),
                        Style::default().fg(fg_comment_header()),
                    ),
                    Span::styled(format!("  {badge_icon}{badge_label}"), badge_style),
                    Span::styled(
                        format!("  {}", format_datetime(submitted_at)),
                        Style::default().fg(crate::ui::theme::palette().detail_divider_fg),
                    ),
                ];
                // Single-line body: inline on header. Multi-line: show below.
                if !body.is_empty() && !body.contains('\n') {
                    let max_preview = body_max_w.saturating_sub(30);
                    header_spans.push(Span::styled(
                        format!("  {}", truncate_str(body, max_preview)),
                        Style::default().fg(crate::ui::theme::palette().detail_meta_fg),
                    ));
                }
                items.push(ConversationRow::new(Line::from(header_spans)));

                if body.contains('\n') {
                    push_markdown_blocks(
                        body,
                        fg_comment_body(),
                        None,
                        ConversationMarkdownWidth::Available(body_max_w),
                        Some(Span::styled("    ", Style::default())),
                        None,
                        &mut items,
                        &mut image_positions,
                        &mut media_map,
                        app,
                    );
                }

                // Quote target for review header/body lines
                let review_quote = if body.is_empty() {
                    None
                } else {
                    Some((author.clone(), body.clone()))
                };
                quote_map.resize(items.len(), review_quote);
                reply_map.resize(items.len(), None);
                media_map.resize(items.len(), None);
                reaction_map.resize(items.len(), None);

                if !threads.is_empty() {
                    items.push(ConversationRow::new(Line::from("")));
                    quote_map.resize(items.len(), None);
                    reply_map.resize(items.len(), None);
                    media_map.resize(items.len(), None);
                    reaction_map.resize(items.len(), None);
                }

                // Each thread as an independent card
                for thread in threads {
                    let resolved_tag = if thread.is_resolved {
                        " [resolved]"
                    } else if thread.is_outdated {
                        " [outdated]"
                    } else {
                        ""
                    };
                    // First comment is the default quote target for thread chrome
                    let thread_quote = thread
                        .comments
                        .first()
                        .map(|c| (c.author.clone(), c.body.clone()));

                    // File path as top border title
                    let line_num = thread
                        .line
                        .or(thread.original_line)
                        .map(|l| format!(":{l}"))
                        .unwrap_or_default();
                    let path_label = format!(" {}{line_num}{resolved_tag} ", thread.path,);
                    let top_border = Line::from(vec![
                        Span::styled("╭ ", Style::default().fg(fg_comment_border())),
                        Span::styled(path_label, Style::default().fg(crate::ui::theme::cyan())),
                    ]);
                    items.push(ConversationRow::new(top_border));

                    // Code context snippet with syntax highlighting (quote style)
                    let snippet = extract_code_context(thread, diff_files, 3);
                    if !snippet.is_empty() {
                        let syntax = find_syntax(&thread.path, app.syntax_set());
                        let quote_bar = Span::styled("▎", Style::default().fg(fg_code_quote_bar()));
                        for (dl, ln_label) in &snippet {
                            use crate::types::DiffLine as DL;
                            let mut spans = vec![quote_bar.clone()];
                            match dl {
                                DL::Context(s) => {
                                    spans.push(Span::styled(
                                        format!("{ln_label} "),
                                        Style::default().fg(fg_line_number()).bg(bg_context()),
                                    ));
                                    spans.push(Span::styled(
                                        "  ",
                                        Style::default().bg(bg_context()),
                                    ));
                                    spans.extend(highlight_context(s, syntax, app));
                                }
                                DL::Added(s) => {
                                    spans.push(Span::styled(
                                        format!("{ln_label} "),
                                        Style::default().fg(fg_line_number()).bg(bg_added()),
                                    ));
                                    spans.push(Span::styled(
                                        "+ ",
                                        Style::default()
                                            .fg(crate::ui::theme::green())
                                            .bg(bg_added()),
                                    ));
                                    spans.extend(highlight_content(
                                        s,
                                        syntax,
                                        app,
                                        Some(bg_added()),
                                    ));
                                }
                                DL::Removed(s) => {
                                    spans.push(Span::styled(
                                        format!("{ln_label} "),
                                        Style::default().fg(fg_line_number()).bg(bg_removed()),
                                    ));
                                    spans.push(Span::styled(
                                        "- ",
                                        Style::default()
                                            .fg(crate::ui::theme::red())
                                            .bg(bg_removed()),
                                    ));
                                    spans.extend(highlight_content(
                                        s,
                                        syntax,
                                        app,
                                        Some(bg_removed()),
                                    ));
                                }
                                DL::Header(s) => {
                                    spans.push(Span::styled(
                                        format!("     {s}"),
                                        Style::default()
                                            .fg(crate::ui::theme::dark_gray())
                                            .bg(bg_hunk_header()),
                                    ));
                                }
                            }
                            items.push(ConversationRow::new(Line::from(spans)));
                        }
                    }
                    // Border + code snippet lines → thread's first comment
                    let thread_reply_id = thread.comments.first().map(|c| c.id);
                    let thread_reaction_target = thread
                        .comments
                        .first()
                        .map(|c| ReactionTarget::ReviewComment(c.id));
                    quote_map.resize(items.len(), thread_quote.clone());
                    reply_map.resize(items.len(), thread_reply_id);
                    media_map.resize(items.len(), None);
                    reaction_map.resize(items.len(), thread_reaction_target.clone());

                    // Comment thread
                    for (ci, comment) in thread.comments.iter().enumerate() {
                        if ci > 0 {
                            items.push(ConversationRow::new(Line::from(Span::styled(
                                "│ ",
                                Style::default().fg(fg_comment_bar()),
                            ))));
                        }
                        let indent = if ci > 0 { "  " } else { "" };
                        let comment_header = Line::from(vec![
                            Span::styled("│ ", Style::default().fg(fg_comment_bar())),
                            Span::styled(
                                format!("{indent}@{}", comment.author),
                                Style::default()
                                    .fg(fg_comment_header())
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                format!("  {}", format_datetime(&comment.created_at)),
                                Style::default().fg(crate::ui::theme::dark_gray()),
                            ),
                        ]);
                        items.push(ConversationRow::new(comment_header));
                        let body_indent = if ci > 0 { "│   " } else { "│ " };
                        push_markdown_blocks(
                            &comment.body,
                            fg_comment_body(),
                            None,
                            ConversationMarkdownWidth::Available(body_max_w),
                            Some(Span::styled(
                                body_indent,
                                Style::default().fg(fg_comment_bar()),
                            )),
                            None,
                            &mut items,
                            &mut image_positions,
                            &mut media_map,
                            app,
                        );
                        if let Some(reaction_line) = format_reactions(&comment.reactions) {
                            items.push(ConversationRow::new(Line::from(vec![
                                Span::styled(body_indent, Style::default().fg(fg_comment_bar())),
                                Span::raw(" "),
                            ])));
                            items.push(ConversationRow::new(reaction_line));
                            media_map.resize(items.len(), None);
                        }
                        // Each comment's lines → that comment
                        let comment_reply_id = Some(comment.id);
                        let comment_reaction_target =
                            Some(ReactionTarget::ReviewComment(comment.id));
                        quote_map.resize(
                            items.len(),
                            Some((comment.author.clone(), comment.body.clone())),
                        );
                        reply_map.resize(items.len(), comment_reply_id);
                        media_map.resize(items.len(), None);
                        reaction_map.resize(items.len(), comment_reaction_target);
                    }

                    // Bottom border
                    items.push(ConversationRow::new(Line::from(Span::styled(
                        "╰───",
                        Style::default().fg(fg_comment_border()),
                    ))));
                    items.push(ConversationRow::new(Line::from("")));
                    quote_map.resize(items.len(), None);
                    reply_map.resize(items.len(), None);
                    media_map.resize(items.len(), None);
                    reaction_map.resize(items.len(), None);
                }

                // Extra spacing after review group if no threads
                if threads.is_empty() {
                    items.push(ConversationRow::new(Line::from("")));
                    quote_map.resize(items.len(), None);
                    reply_map.resize(items.len(), None);
                    media_map.resize(items.len(), None);
                    reaction_map.resize(items.len(), None);
                }
            }
        }
    }

    // CI status at the bottom
    if show_checks {
        let mut ci_mapping: Vec<Option<usize>> = vec![None; items.len()];
        app.set_ci_success_summary_line(usize::MAX);

        if let Screen::Review(idx) = app.screen()
            && let Some(pr) = app.pull_requests().get(*idx)
        {
            let has_ci = !pr.check_runs.is_empty();
            if has_ci {
                use crate::types::ChecksState;

                let sep = "─".repeat(inner.width.saturating_sub(2) as usize);
                items.push(ConversationRow::new(Line::from(Span::styled(
                    sep,
                    Style::default().fg(crate::ui::theme::dark_gray()),
                ))));
                ci_mapping.push(None);
                items.push(ConversationRow::new(Line::from("")));
                ci_mapping.push(None);

                {
                    let (icon, icon_color) = pr.checks_icon();
                    let summary_label = ci_summary_label(pr);
                    items.push(ConversationRow::new(Line::from(vec![
                        Span::styled(format!("  {icon} "), Style::default().fg(icon_color)),
                        Span::styled(
                            summary_label,
                            Style::default().fg(icon_color).add_modifier(Modifier::BOLD),
                        ),
                    ])));
                    ci_mapping.push(None);
                    items.push(ConversationRow::new(Line::from("")));
                    ci_mapping.push(None);

                    let non_success: Vec<(usize, &crate::types::CheckRun)> = pr
                        .check_runs
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| r.state != ChecksState::Success)
                        .collect();
                    let success: Vec<(usize, &crate::types::CheckRun)> = pr
                        .check_runs
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| r.state == ChecksState::Success)
                        .collect();

                    for &(ri, run) in &non_success {
                        let (run_icon, run_color) = run.status_icon();
                        let duration = ci_run_duration_label(run);
                        let conclusion_hint = match run.conclusion.as_str() {
                            "TIMED_OUT" => " (timed out)",
                            "CANCELLED" => " (cancelled)",
                            "STARTUP_FAILURE" => " (startup failure)",
                            _ => "",
                        };

                        let mut spans = vec![
                            Span::styled(
                                format!("    {run_icon} "),
                                Style::default().fg(run_color),
                            ),
                            Span::styled(&run.name, Style::default().fg(meta_value_fg())),
                        ];
                        if !conclusion_hint.is_empty() {
                            spans.push(Span::styled(conclusion_hint, crate::ui::theme::muted()));
                        }
                        if !duration.is_empty() {
                            spans.push(Span::styled(
                                format!("  {duration}"),
                                Style::default().fg(crate::ui::theme::dark_gray()),
                            ));
                        }
                        items.push(ConversationRow::new(Line::from(spans)));
                        ci_mapping.push(Some(ri));

                        if let Some(line) = run.output_summary.lines().next() {
                            // One-line teaser; full log is one Enter away (opens details_url)
                            let display =
                                super::helpers::truncate_str(line, body_max_w.saturating_sub(8));
                            items.push(ConversationRow::new(Line::from(vec![
                                Span::raw("        "),
                                Span::styled(
                                    display,
                                    Style::default().fg(crate::ui::theme::palette().detail_dim_fg),
                                ),
                            ])));
                            ci_mapping.push(Some(ri));
                        }
                    }

                    if !success.is_empty() {
                        if !non_success.is_empty() {
                            items.push(ConversationRow::new(Line::from("")));
                            ci_mapping.push(None);
                        }

                        let collapsed = app.ci_success_collapsed();
                        let arrow = crate::ui::icons::group_chevron(collapsed);
                        app.set_ci_success_summary_line(items.len());
                        items.push(ConversationRow::new(Line::from(vec![
                            Span::styled(
                                format!("    {arrow} "),
                                Style::default().fg(crate::ui::theme::green()),
                            ),
                            Span::styled(
                                format!("{} passed", success.len()),
                                Style::default().fg(crate::ui::theme::green()),
                            ),
                        ])));
                        ci_mapping.push(None);

                        if !collapsed {
                            for &(ri, run) in &success {
                                let duration = match (&run.started_at, &run.completed_at) {
                                    (Some(s), Some(c)) => super::helpers::format_duration(s, c),
                                    _ => String::new(),
                                };
                                let mut spans = vec![
                                    Span::styled(
                                        format!(
                                            "    {} ",
                                            crate::ui::icons::ci_symbol(
                                                crate::ui::icons::CiIconKind::Success
                                            )
                                        ),
                                        Style::default().fg(crate::ui::theme::green()),
                                    ),
                                    Span::styled(&run.name, Style::default().fg(meta_value_fg())),
                                ];
                                if !duration.is_empty() {
                                    spans.push(Span::styled(
                                        format!("  {duration}"),
                                        Style::default().fg(crate::ui::theme::dark_gray()),
                                    ));
                                }
                                items.push(ConversationRow::new(Line::from(spans)));
                                ci_mapping.push(Some(ri));
                            }
                        }
                    }
                }

                items.push(ConversationRow::new(Line::from("")));
                ci_mapping.push(None);
            }
        }

        app.set_ci_line_to_run(ci_mapping);
    }

    // Sync maps for CI lines and finalize
    quote_map.resize(items.len(), None);
    reply_map.resize(items.len(), None);
    media_map.resize(items.len(), None);
    reaction_map.resize(items.len(), None);
    jump_map.resize(items.len(), None);
    app.set_conv_quote_map(quote_map);
    app.set_conv_reply_map(reply_map);
    app.set_conv_media_map(media_map);
    app.set_conv_image_positions(image_positions.clone());
    app.set_conv_reaction_map(reaction_map);
    app.set_conv_jump_map(jump_map);

    app.set_pr_panel_total_lines(items.len());
    app.set_conversation_row_texts(items.iter().map(ConversationRow::plain_text).collect());

    let total_lines = items.len();
    let max_scroll = total_lines.saturating_sub(visible_height);
    let scroll = app.diff_scroll().min(max_scroll);
    let cursor = app.diff_cursor();

    if focused && let Some(item) = items.get_mut(cursor) {
        item.style = Style::default().bg(cursor_bg());
    }

    let visible_items: Vec<ListItem> = items
        .into_iter()
        .skip(scroll)
        .take(visible_height)
        .map(ConversationRow::into_list_item)
        .collect();

    let list = List::new(visible_items);
    frame.render_widget(list, content_area);
    for (row_idx, col, width, target) in facet_clicks {
        if row_idx >= scroll && row_idx < scroll + visible_height {
            let screen_y = content_area.y + (row_idx - scroll) as u16;
            let col = col as u16;
            if col < content_area.width && width > 0 {
                let clamped_w = (width as u16).min(content_area.width.saturating_sub(col));
                if clamped_w > 0 {
                    app.register_click_region(
                        Rect::new(content_area.x + col, screen_y, clamped_w, 1),
                        target,
                    );
                }
            }
        }
    }
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        area,
        total_lines,
        visible_height,
        scroll,
        focused,
    );

    // Render cached images as overlays on top of the list
    render_image_overlays(frame, app, &image_positions, content_area, scroll);
}
