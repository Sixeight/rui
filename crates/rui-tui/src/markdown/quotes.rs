use std::borrow::Cow;
use std::ops::{Range, RangeInclusive};

use pulldown_cmark::{BlockQuoteKind, Event, Parser, Tag, TagEnd};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use syntect::{highlighting::Theme, parsing::SyntaxSet};

use super::{
    ALERT_CAUTION_FG, ALERT_IMPORTANT_FG, ALERT_NOTE_FG, ALERT_TIP_FG, ALERT_WARNING_FG,
    ContentBlock, RenderOptions, Renderer, is_blank_line, is_code_block_line, is_list_marker_span,
    is_quote_border_span, is_rendered_table_line, is_task_marker_span,
    list_continuation_indent_style, md_options, restyle_markdown_blocks, restyle_markdown_lines,
};
use crate::ui::theme;

const MAX_QUOTE_NESTING: usize = 8;

fn alert_color(kind: BlockQuoteKind) -> Color {
    match kind {
        BlockQuoteKind::Note => ALERT_NOTE_FG,
        BlockQuoteKind::Tip => ALERT_TIP_FG,
        BlockQuoteKind::Important => ALERT_IMPORTANT_FG,
        BlockQuoteKind::Warning => ALERT_WARNING_FG,
        BlockQuoteKind::Caution => ALERT_CAUTION_FG,
    }
}

fn alert_label(kind: BlockQuoteKind) -> &'static str {
    match kind {
        BlockQuoteKind::Note => "Note",
        BlockQuoteKind::Tip => "Tip",
        BlockQuoteKind::Important => "Important",
        BlockQuoteKind::Warning => "Warning",
        BlockQuoteKind::Caution => "Caution",
    }
}

fn alert_icon(kind: BlockQuoteKind) -> &'static str {
    match kind {
        BlockQuoteKind::Note => "\u{2139}\u{fe0f}",
        BlockQuoteKind::Tip => "\u{1f4a1}",
        BlockQuoteKind::Important => "\u{2757}",
        BlockQuoteKind::Warning => "\u{26a0}\u{fe0f}",
        BlockQuoteKind::Caution => "\u{1f534}",
    }
}

fn style_with_bg(mut style: Style, bg: Option<Color>) -> Style {
    if let Some(bg) = bg {
        style = style.bg(bg);
    }
    style
}

struct TopLevelQuote {
    range: Range<usize>,
    kind: Option<BlockQuoteKind>,
}

fn collect_top_level_blockquotes(markdown: &str) -> (Vec<TopLevelQuote>, String) {
    let parser = Parser::new_ext(markdown, md_options());
    let ref_defs: String = parser
        .reference_definitions()
        .iter()
        .map(|(label, def)| format!("[{label}]: <{}>", def.dest))
        .collect::<Vec<_>>()
        .join("\n");

    let mut quotes = Vec::new();
    let mut bq_depth = 0usize;
    let mut list_depth = 0usize;
    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(Tag::List(_)) => list_depth += 1,
            Event::End(TagEnd::List(_)) => list_depth = list_depth.saturating_sub(1),
            Event::Start(Tag::BlockQuote(kind)) => {
                if bq_depth == 0 && list_depth == 0 {
                    quotes.push(TopLevelQuote { range, kind });
                }
                bq_depth += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => bq_depth = bq_depth.saturating_sub(1),
            _ => {}
        }
    }
    (quotes, ref_defs)
}

fn has_renderable_markdown(chunk: &str) -> bool {
    Parser::new_ext(chunk, md_options()).next().is_some()
}

fn with_ref_defs<'a>(slice: &'a str, ref_defs: &str) -> Cow<'a, str> {
    if ref_defs.is_empty() {
        Cow::Borrowed(slice)
    } else {
        Cow::Owned(format!("{slice}\n\n{ref_defs}"))
    }
}

fn line_number_at_byte(markdown: &str, byte_offset: usize) -> u64 {
    1 + markdown[..byte_offset]
        .bytes()
        .filter(|&b| b == b'\n')
        .count() as u64
}

fn shift_highlighted_lines(
    highlighted: &[RangeInclusive<u64>],
    start_line: u64,
) -> Vec<RangeInclusive<u64>> {
    if highlighted.is_empty() {
        return Vec::new();
    }
    let offset = start_line.saturating_sub(1);
    highlighted
        .iter()
        .filter_map(|range| {
            if *range.end() < start_line {
                return None;
            }
            let lo = range.start().saturating_sub(offset).max(1);
            let hi = range.end().saturating_sub(offset);
            (lo <= hi).then_some(lo..=hi)
        })
        .collect()
}

fn is_line_highlighted(highlighted: &[RangeInclusive<u64>], line_num: u64) -> bool {
    highlighted.iter().any(|range| range.contains(&line_num))
}

fn strip_blockquote_line(line: &str) -> String {
    let trimmed = line.strip_suffix('\r').unwrap_or(line);
    let leading_spaces = trimmed.bytes().take_while(|&b| b == b' ').count().min(3);
    let after_spaces = &trimmed[leading_spaces..];
    let Some(after_gt) = after_spaces.strip_prefix('>') else {
        return trimmed.to_string();
    };
    if let Some(rest) = after_gt.strip_prefix(' ') {
        rest.to_string()
    } else if let Some(rest) = after_gt.strip_prefix('\t') {
        format!("  {rest}")
    } else {
        after_gt.to_string()
    }
}

fn strip_blockquote_level(raw: &str, alert_kind: Option<BlockQuoteKind>) -> (String, u64) {
    let mut lines: Vec<String> = raw.split('\n').map(strip_blockquote_line).collect();
    let mut skipped_lines = 0u64;

    if alert_kind.is_some() && !lines.is_empty() {
        lines.remove(0);
        skipped_lines += 1;
        while lines.first().is_some_and(|line| line.trim().is_empty()) {
            lines.remove(0);
            skipped_lines += 1;
        }
    }

    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }

    (lines.join("\n"), skipped_lines)
}

fn build_alert_header_line(
    kind: BlockQuoteKind,
    bg: Option<Color>,
    highlighted: bool,
    highlight_style: Style,
) -> Line<'static> {
    let fg = alert_color(kind);
    let mut border_style = style_with_bg(Style::default().fg(fg), bg);
    let mut label_style = style_with_bg(Style::default().fg(fg).add_modifier(Modifier::BOLD), bg);
    if highlighted {
        border_style = border_style.patch(highlight_style);
        label_style = label_style.patch(highlight_style);
    }
    Line::from(vec![
        Span::styled("▎ ", border_style),
        Span::styled(
            format!("{} {}", alert_icon(kind), alert_label(kind)),
            label_style,
        ),
    ])
}

fn prefix_quote_line(
    mut line: Line<'static>,
    border_style: Style,
    highlight_style: Style,
) -> Line<'static> {
    let mut effective_border = border_style;
    if highlight_style.bg.is_some()
        && line
            .spans
            .iter()
            .any(|span| !span.content.is_empty() && span.style.bg == highlight_style.bg)
    {
        effective_border = effective_border.patch(highlight_style);
    }
    if is_blank_line(&line) {
        return Line::from(Span::styled("▎ ", effective_border));
    }
    line.spans.insert(0, Span::styled("▎ ", effective_border));
    line
}

fn is_hr_line(line: &Line<'_>) -> bool {
    line.spans.len() == 1
        && !line.spans[0].content.is_empty()
        && line.spans[0].content.chars().all(|c| c == '─')
}

pub(super) fn collapse_duplicate_blank_lines(lines: &mut Vec<Line<'static>>) {
    let mut prev_blank = false;
    lines.retain(|line| {
        let blank = is_blank_line(line);
        let keep = !(blank && prev_blank);
        prev_blank = blank;
        keep
    });
}

pub(super) fn collapse_duplicate_blank_blocks(blocks: &mut Vec<ContentBlock>) {
    let mut prev_blank = false;
    blocks.retain(|block| {
        let blank = matches!(block, ContentBlock::Text(line) if is_blank_line(line));
        let keep = !(blank && prev_blank);
        prev_blank = blank;
        keep
    });
}

pub(super) fn indent_list_soft_breaks_in_lines(lines: &mut [Line<'static>]) {
    let mut active_list_indent: Option<(usize, Option<Color>)> = None;
    for line in lines {
        if is_blank_line(line)
            || is_code_block_line(line)
            || is_rendered_table_line(line)
            || is_hr_line(line)
            || line.spans.first().is_some_and(is_quote_border_span)
        {
            active_list_indent = None;
            continue;
        }
        if let Some(marker) = line.spans.first().filter(|span| is_list_marker_span(span)) {
            let mut indent = marker.width();
            if let Some(task) = line.spans.get(1).filter(|span| is_task_marker_span(span)) {
                indent += task.width();
            }
            active_list_indent = Some((indent, marker.style.bg));
            continue;
        }
        if let Some((indent, indent_bg)) = active_list_indent {
            let bg = line
                .spans
                .first()
                .and_then(|span| span.style.bg)
                .or(indent_bg);
            line.spans.insert(
                0,
                Span::styled(" ".repeat(indent), list_continuation_indent_style(bg)),
            );
        }
    }
}

pub(super) fn indent_list_soft_breaks_in_blocks(blocks: &mut [ContentBlock]) {
    let mut active_list_indent: Option<(usize, Option<Color>)> = None;
    for block in blocks {
        match block {
            ContentBlock::Text(line) => {
                if is_blank_line(line)
                    || is_code_block_line(line)
                    || is_rendered_table_line(line)
                    || is_hr_line(line)
                    || line.spans.first().is_some_and(is_quote_border_span)
                {
                    active_list_indent = None;
                    continue;
                }
                if let Some(marker) = line.spans.first().filter(|span| is_list_marker_span(span)) {
                    let mut indent = marker.width();
                    if let Some(task) = line.spans.get(1).filter(|span| is_task_marker_span(span)) {
                        indent += task.width();
                    }
                    active_list_indent = Some((indent, marker.style.bg));
                    continue;
                }
                if let Some((indent, indent_bg)) = active_list_indent {
                    let bg = line
                        .spans
                        .first()
                        .and_then(|span| span.style.bg)
                        .or(indent_bg);
                    line.spans.insert(
                        0,
                        Span::styled(" ".repeat(indent), list_continuation_indent_style(bg)),
                    );
                }
            }
            ContentBlock::Table(table) => {
                active_list_indent = None;
                for row in &mut table.rows {
                    for cell in row {
                        indent_list_soft_breaks_in_blocks(&mut cell.content);
                    }
                }
            }
            _ => {
                active_list_indent = None;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_plain_lines(
    renderer: &mut Renderer,
    markdown: &str,
    width: usize,
    base_fg: Color,
    bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    repo_base_url: &str,
    highlighted_lines: &[RangeInclusive<u64>],
    highlight_style: Style,
    in_blockquote: bool,
) -> Vec<Line<'static>> {
    let mat_syntax_ctx = if theme::is_light() { None } else { syntax_ctx };
    let mut lines = renderer.render_lines(
        markdown,
        &RenderOptions {
            width,
            base_fg,
            bg,
            syntax_ctx: mat_syntax_ctx,
            repo_base_url: Some(repo_base_url),
            highlighted_lines,
            highlight_style,
            ..RenderOptions::default()
        },
    );
    restyle_markdown_lines(&mut lines, bg, syntax_ctx, in_blockquote);
    indent_list_soft_breaks_in_lines(&mut lines);
    collapse_duplicate_blank_lines(&mut lines);
    lines
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_lines_with_quotes(
    renderer: &mut Renderer,
    markdown: &str,
    width: usize,
    base_fg: Color,
    bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    repo_base_url: &str,
    highlighted_lines: &[RangeInclusive<u64>],
    highlight_style: Style,
) -> Vec<Line<'static>> {
    render_lines_recursive(
        renderer,
        markdown,
        "",
        width,
        base_fg,
        bg,
        syntax_ctx,
        repo_base_url,
        highlighted_lines,
        highlight_style,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_lines_recursive(
    renderer: &mut Renderer,
    markdown: &str,
    inherited_ref_defs: &str,
    width: usize,
    base_fg: Color,
    bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    repo_base_url: &str,
    highlighted_lines: &[RangeInclusive<u64>],
    highlight_style: Style,
    depth: usize,
) -> Vec<Line<'static>> {
    let in_blockquote = depth > 0;
    if depth >= MAX_QUOTE_NESTING || !markdown.contains('>') {
        let doc = with_ref_defs(markdown, inherited_ref_defs);
        return render_plain_lines(
            renderer,
            &doc,
            width,
            base_fg,
            bg,
            syntax_ctx,
            repo_base_url,
            highlighted_lines,
            highlight_style,
            in_blockquote,
        );
    }

    let (quotes, local_ref_defs) = collect_top_level_blockquotes(markdown);
    if quotes.is_empty() {
        let doc = with_ref_defs(markdown, inherited_ref_defs);
        return render_plain_lines(
            renderer,
            &doc,
            width,
            base_fg,
            bg,
            syntax_ctx,
            repo_base_url,
            highlighted_lines,
            highlight_style,
            in_blockquote,
        );
    }

    let combined_ref_defs = match (inherited_ref_defs.is_empty(), local_ref_defs.is_empty()) {
        (true, true) => String::new(),
        (false, true) => inherited_ref_defs.to_string(),
        (true, false) => local_ref_defs,
        (false, false) => format!("{local_ref_defs}\n{inherited_ref_defs}"),
    };

    let base_style = style_with_bg(Style::default().fg(base_fg), bg);
    let mut output: Vec<Line<'static>> = Vec::new();
    let push_separator = |output: &mut Vec<Line<'static>>| {
        if !output.is_empty() && !output.last().is_some_and(is_blank_line) {
            output.push(Line::from(Span::styled(String::new(), base_style)));
        }
    };

    let mut cursor = 0usize;
    for TopLevelQuote { range, kind } in quotes {
        if range.start > cursor {
            let before = &markdown[cursor..range.start];
            if has_renderable_markdown(before) {
                push_separator(&mut output);
                let start_line = line_number_at_byte(markdown, cursor);
                let shifted = shift_highlighted_lines(highlighted_lines, start_line);
                let doc = with_ref_defs(before, &combined_ref_defs);
                output.extend(render_plain_lines(
                    renderer,
                    &doc,
                    width,
                    base_fg,
                    bg,
                    syntax_ctx,
                    repo_base_url,
                    &shifted,
                    highlight_style,
                    in_blockquote,
                ));
            }
        }

        let raw_quote = &markdown[range.clone()];
        let quote_start_line = line_number_at_byte(markdown, range.start);
        let (inner_md, skipped_lines) = strip_blockquote_level(raw_quote, kind);

        push_separator(&mut output);
        if inner_md == raw_quote {
            let shifted = shift_highlighted_lines(highlighted_lines, quote_start_line);
            let doc = with_ref_defs(raw_quote, &combined_ref_defs);
            output.extend(render_plain_lines(
                renderer,
                &doc,
                width,
                base_fg,
                bg,
                syntax_ctx,
                repo_base_url,
                &shifted,
                highlight_style,
                in_blockquote,
            ));
            cursor = range.end;
            continue;
        }

        let border_fg = kind.map_or_else(theme::blockquote_border_fg, alert_color);
        let border_style = style_with_bg(Style::default().fg(border_fg), bg);
        let has_inner = has_renderable_markdown(&inner_md);

        if let Some(alert_kind) = kind {
            let header_highlighted = is_line_highlighted(highlighted_lines, quote_start_line);
            output.push(build_alert_header_line(
                alert_kind,
                bg,
                header_highlighted,
                highlight_style,
            ));
            if has_inner {
                let mut sep_style = border_style;
                if header_highlighted
                    && is_line_highlighted(highlighted_lines, quote_start_line + skipped_lines)
                {
                    sep_style = sep_style.patch(highlight_style);
                }
                output.push(Line::from(Span::styled("▎ ", sep_style)));
            }
        }

        if has_inner {
            let inner_start_line = quote_start_line + skipped_lines;
            let shifted = shift_highlighted_lines(highlighted_lines, inner_start_line);
            let inner_width = if width == 0 {
                0
            } else {
                width.saturating_sub(2).max(1)
            };
            let inner_lines = render_lines_recursive(
                renderer,
                &inner_md,
                &combined_ref_defs,
                inner_width,
                theme::blockquote_fg(),
                bg,
                syntax_ctx,
                repo_base_url,
                &shifted,
                highlight_style,
                depth + 1,
            );
            output.extend(
                inner_lines
                    .into_iter()
                    .map(|line| prefix_quote_line(line, border_style, highlight_style)),
            );
        } else if kind.is_none() {
            output.push(Line::from(Span::styled("▎ ", border_style)));
        }

        cursor = range.end;
    }

    if cursor < markdown.len() {
        let tail = &markdown[cursor..];
        if has_renderable_markdown(tail) {
            push_separator(&mut output);
            let start_line = line_number_at_byte(markdown, cursor);
            let shifted = shift_highlighted_lines(highlighted_lines, start_line);
            let doc = with_ref_defs(tail, &combined_ref_defs);
            output.extend(render_plain_lines(
                renderer,
                &doc,
                width,
                base_fg,
                bg,
                syntax_ctx,
                repo_base_url,
                &shifted,
                highlight_style,
                in_blockquote,
            ));
        }
    }

    if output.is_empty() {
        output.push(Line::from(Span::styled(String::new(), base_style)));
    }
    output
}

#[allow(clippy::too_many_arguments)]
fn render_plain_blocks(
    renderer: &mut Renderer,
    markdown: &str,
    width: usize,
    base_fg: Color,
    bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    repo_base_url: &str,
    in_blockquote: bool,
) -> Vec<ContentBlock> {
    let mat_syntax_ctx = if theme::is_light() { None } else { syntax_ctx };
    let mut blocks = renderer.render_blocks(
        markdown,
        &RenderOptions {
            width,
            base_fg,
            bg,
            syntax_ctx: mat_syntax_ctx,
            repo_base_url: Some(repo_base_url),
            ..RenderOptions::default()
        },
    );
    restyle_markdown_blocks(&mut blocks, bg, syntax_ctx, in_blockquote);
    indent_list_soft_breaks_in_blocks(&mut blocks);
    collapse_duplicate_blank_blocks(&mut blocks);
    blocks
}

pub(super) fn render_blocks_with_quotes(
    renderer: &mut Renderer,
    markdown: &str,
    width: usize,
    base_fg: Color,
    bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    repo_base_url: &str,
) -> Vec<ContentBlock> {
    render_blocks_recursive(
        renderer,
        markdown,
        "",
        width,
        base_fg,
        bg,
        syntax_ctx,
        repo_base_url,
        0,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_blocks_recursive(
    renderer: &mut Renderer,
    markdown: &str,
    inherited_ref_defs: &str,
    width: usize,
    base_fg: Color,
    bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    repo_base_url: &str,
    depth: usize,
) -> Vec<ContentBlock> {
    let in_blockquote = depth > 0;
    if depth >= MAX_QUOTE_NESTING || !markdown.contains('>') {
        let doc = with_ref_defs(markdown, inherited_ref_defs);
        return render_plain_blocks(
            renderer,
            &doc,
            width,
            base_fg,
            bg,
            syntax_ctx,
            repo_base_url,
            in_blockquote,
        );
    }

    let (quotes, local_ref_defs) = collect_top_level_blockquotes(markdown);
    if quotes.is_empty() {
        let doc = with_ref_defs(markdown, inherited_ref_defs);
        return render_plain_blocks(
            renderer,
            &doc,
            width,
            base_fg,
            bg,
            syntax_ctx,
            repo_base_url,
            in_blockquote,
        );
    }

    let combined_ref_defs = match (inherited_ref_defs.is_empty(), local_ref_defs.is_empty()) {
        (true, true) => String::new(),
        (false, true) => inherited_ref_defs.to_string(),
        (true, false) => local_ref_defs,
        (false, false) => format!("{local_ref_defs}\n{inherited_ref_defs}"),
    };

    let base_style = style_with_bg(Style::default().fg(base_fg), bg);
    let mut output: Vec<ContentBlock> = Vec::new();
    let push_separator = |output: &mut Vec<ContentBlock>| {
        let last_blank = output
            .last()
            .is_some_and(|block| matches!(block, ContentBlock::Text(line) if is_blank_line(line)));
        if !output.is_empty() && !last_blank {
            output.push(ContentBlock::Text(Line::from(Span::styled(
                String::new(),
                base_style,
            ))));
        }
    };

    let mut cursor = 0usize;
    for TopLevelQuote { range, kind } in quotes {
        if range.start > cursor {
            let before = &markdown[cursor..range.start];
            if has_renderable_markdown(before) {
                push_separator(&mut output);
                let doc = with_ref_defs(before, &combined_ref_defs);
                output.extend(render_plain_blocks(
                    renderer,
                    &doc,
                    width,
                    base_fg,
                    bg,
                    syntax_ctx,
                    repo_base_url,
                    in_blockquote,
                ));
            }
        }

        let raw_quote = &markdown[range.clone()];
        let (inner_md, _) = strip_blockquote_level(raw_quote, kind);

        push_separator(&mut output);
        if inner_md == raw_quote {
            let doc = with_ref_defs(raw_quote, &combined_ref_defs);
            output.extend(render_plain_blocks(
                renderer,
                &doc,
                width,
                base_fg,
                bg,
                syntax_ctx,
                repo_base_url,
                in_blockquote,
            ));
            cursor = range.end;
            continue;
        }

        let border_fg = kind.map_or_else(theme::blockquote_border_fg, alert_color);
        let border_style = style_with_bg(Style::default().fg(border_fg), bg);
        let has_inner = has_renderable_markdown(&inner_md);

        if let Some(alert_kind) = kind {
            output.push(ContentBlock::Text(build_alert_header_line(
                alert_kind,
                bg,
                false,
                Style::default(),
            )));
            if has_inner {
                output.push(ContentBlock::Text(Line::from(Span::styled(
                    "▎ ",
                    border_style,
                ))));
            }
        }

        if has_inner {
            let inner_width = if width == 0 {
                0
            } else {
                width.saturating_sub(2).max(1)
            };
            let inner_blocks = render_blocks_recursive(
                renderer,
                &inner_md,
                &combined_ref_defs,
                inner_width,
                theme::blockquote_fg(),
                bg,
                syntax_ctx,
                repo_base_url,
                depth + 1,
            );
            output.extend(inner_blocks.into_iter().map(|block| match block {
                ContentBlock::Text(line) => {
                    ContentBlock::Text(prefix_quote_line(line, border_style, Style::default()))
                }
                other => other,
            }));
        } else if kind.is_none() {
            output.push(ContentBlock::Text(Line::from(Span::styled(
                "▎ ",
                border_style,
            ))));
        }

        cursor = range.end;
    }

    if cursor < markdown.len() {
        let tail = &markdown[cursor..];
        if has_renderable_markdown(tail) {
            push_separator(&mut output);
            let doc = with_ref_defs(tail, &combined_ref_defs);
            output.extend(render_plain_blocks(
                renderer,
                &doc,
                width,
                base_fg,
                bg,
                syntax_ctx,
                repo_base_url,
                in_blockquote,
            ));
        }
    }

    if output.is_empty() {
        output.push(ContentBlock::Text(Line::from(Span::styled(
            String::new(),
            base_style,
        ))));
    }
    output
}
