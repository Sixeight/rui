use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use syntect::{easy::HighlightLines, highlighting::Theme, parsing::SyntaxSet};

#[allow(hidden_glob_reexports)]
use crate::ui::theme::{self, ThemeMode};

pub(crate) mod details;
mod pr_titles;
mod quotes;
pub mod syntax;
mod table_media;
pub(crate) use pr_titles::PrTitleFetchBatch;
use pr_titles::{PrReference, extract_pr_references, group_pr_references, replace_pr_link_titles};

pub use mat::*;

const CACHE_CAPACITY: usize = 256;

#[derive(Hash, PartialEq, Eq)]
struct CacheKey {
    text: u64,
    width: u16,
    foreground: Color,
    background: Option<Color>,
    syntax_context: Option<(usize, usize)>,
    theme_mode: ThemeMode,
    mermaid_images: bool,
}

type MarkdownLink = (String, String);
type CachedLines = (Vec<Line<'static>>, Vec<MarkdownLink>);
type CachedBlocks = (Vec<ContentBlock>, Vec<MarkdownLink>);

#[derive(Default)]
struct MarkdownState {
    renderer: Renderer,
    width: u16,
    repo_base_url: String,
    pr_titles: HashMap<PrReference, String>,
    requested_pr_titles: HashSet<PrReference>,
    pr_title_fetch_queue: Vec<PrReference>,
    comments_version: Option<usize>,
    lines: HashMap<CacheKey, CachedLines>,
    blocks: HashMap<CacheKey, CachedBlocks>,
    line_counts: HashMap<(u64, usize, usize, u16), usize>,
    frame_links: Vec<MarkdownLink>,
}

impl MarkdownState {
    fn clear_documents(&mut self) {
        self.lines.clear();
        self.blocks.clear();
        self.line_counts.clear();
    }

    fn record_frame_links(&mut self, links: &[(String, String)]) {
        self.frame_links.extend(links.iter().cloned());
    }

    fn cache_key(
        &mut self,
        text: &str,
        foreground: Color,
        background: Option<Color>,
        comments_version: usize,
        syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    ) -> CacheKey {
        if self.comments_version != Some(comments_version) {
            self.clear_documents();
            self.comments_version = Some(comments_version);
        }
        CacheKey {
            text: crate::app::hash_str(text),
            width: self.width,
            foreground,
            background,
            syntax_context: syntax_ctx.map(|(syntax, theme)| {
                (
                    std::ptr::from_ref(syntax) as usize,
                    std::ptr::from_ref(theme) as usize,
                )
            }),
            theme_mode: theme::mode(),
            mermaid_images: crate::rich::mermaid_images_enabled(),
        }
    }

    fn render_lines(
        &mut self,
        text: &str,
        base_fg: Color,
        bg: Option<Color>,
        syntax_ctx: Option<(&SyntaxSet, &Theme)>,
        highlighted_lines: &[RangeInclusive<u64>],
        highlight_style: Style,
    ) -> (Vec<Line<'static>>, Vec<(String, String)>) {
        let markdown = self.prepare_markdown(text);
        let links = extract_markdown_link_labels(&markdown);
        let lines = quotes::render_lines_with_quotes(
            &mut self.renderer,
            &markdown,
            usize::from(self.width),
            base_fg,
            bg,
            syntax_ctx,
            &self.repo_base_url,
            highlighted_lines,
            highlight_style,
        );
        (lines, links)
    }

    fn render_blocks(
        &mut self,
        text: &str,
        base_fg: Color,
        bg: Option<Color>,
        syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    ) -> (Vec<ContentBlock>, Vec<(String, String)>) {
        let mut prepared = self.prepare_markdown(text);
        if crate::rich::mermaid_images_enabled() {
            prepared = crate::rich::mermaid::rewrite_mermaid_fences_to_images(
                &prepared,
                theme::is_light(),
            );
        }
        let markdown = table_media::normalize_table_media(&prepared);
        let links = extract_markdown_link_labels(&markdown);
        let blocks = quotes::render_blocks_with_quotes(
            &mut self.renderer,
            &markdown,
            usize::from(self.width),
            base_fg,
            bg,
            syntax_ctx,
            &self.repo_base_url,
        );
        (blocks, links)
    }

    fn prepare_markdown(&mut self, text: &str) -> String {
        for reference in extract_pr_references(text, &self.repo_base_url) {
            if !self.pr_titles.contains_key(&reference)
                && self.requested_pr_titles.insert(reference.clone())
            {
                self.pr_title_fetch_queue.push(reference);
            }
        }
        let markdown = replace_pr_link_titles(text, &self.repo_base_url, &self.pr_titles);
        strip_control_char_references(&rui_core::terminal_text::strip_control_chars(&markdown))
    }

    fn cache_pr_titles(&mut self, owner: &str, repo: &str, titles: Vec<(u64, String)>) -> bool {
        let mut changed = false;
        for (number, title) in titles {
            let reference = PrReference {
                owner: owner.to_string(),
                repo: repo.to_string(),
                number,
            };
            if self.pr_titles.get(&reference) != Some(&title) {
                self.pr_titles.insert(reference, title);
                changed = true;
            }
        }
        if changed {
            self.clear_documents();
        }
        changed
    }
}

thread_local! {
    static STATE: RefCell<MarkdownState> = RefCell::new(MarkdownState::default());
}

pub(super) const ALERT_NOTE_FG: Color = Color::Rgb(31, 111, 235);
pub(super) const ALERT_TIP_FG: Color = Color::Rgb(26, 127, 55);
pub(super) const ALERT_IMPORTANT_FG: Color = Color::Rgb(130, 80, 223);
pub(super) const ALERT_WARNING_FG: Color = Color::Rgb(191, 135, 0);
pub(super) const ALERT_CAUTION_FG: Color = Color::Rgb(218, 54, 51);

fn is_alert_color(color: Color) -> bool {
    matches!(
        color,
        ALERT_NOTE_FG | ALERT_TIP_FG | ALERT_IMPORTANT_FG | ALERT_WARNING_FG | ALERT_CAUTION_FG
    )
}

pub(super) fn is_quote_border_span(span: &Span<'_>) -> bool {
    span.content == "▎ "
        && span.style.fg.is_some_and(|fg| {
            fg == BLOCKQUOTE_BORDER_FG || fg == theme::blockquote_border_fg() || is_alert_color(fg)
        })
}

fn is_code_block_border_span(span: &Span<'_>) -> bool {
    span.content == "▎ "
        && (span
            .style
            .fg
            .is_some_and(|fg| fg == CODE_BLOCK_BORDER_FG || fg == theme::code_block_border_fg())
            || span.style.bg == Some(CODE_BLOCK_BG))
}

fn is_continuation_border_span(span: &Span<'_>) -> bool {
    is_quote_border_span(span) || is_code_block_border_span(span)
}

fn callout_border_style(line: &Line<'_>) -> Option<Style> {
    let first = line.spans.first()?;
    if first.content == "▎ " && first.style.fg.is_some_and(is_alert_color) {
        Some(first.style)
    } else {
        None
    }
}

fn is_callout_header_line(line: &Line<'_>) -> bool {
    let Some(border_style) = callout_border_style(line) else {
        return false;
    };
    line.spans.len() == 2
        && line.spans[1].style.fg == border_style.fg
        && line.spans[1].style.add_modifier.contains(Modifier::BOLD)
        && matches!(
            line.spans[1].content.as_ref(),
            "\u{2139}\u{fe0f} Note"
                | "\u{1f4a1} Tip"
                | "\u{2757} Important"
                | "\u{26a0}\u{fe0f} Warning"
                | "\u{1f534} Caution"
        )
}

pub(super) fn is_blank_line(line: &Line<'_>) -> bool {
    line.spans.iter().all(|span| span.content.is_empty())
}

pub(super) fn list_continuation_indent_style(bg: Option<Color>) -> Style {
    let mut style = Style::default().fg(theme::text_muted());
    if let Some(bg) = bg {
        style = style.bg(bg);
    }
    style
}

fn is_list_continuation_indent_span(span: &Span<'_>) -> bool {
    !span.content.is_empty()
        && span.content.bytes().all(|b| b == b' ')
        && span
            .style
            .fg
            .is_some_and(|fg| fg == LIST_MARKER_FG || fg == theme::text_muted())
}

pub(super) fn is_list_marker_span(span: &Span<'_>) -> bool {
    let muted_fg = span
        .style
        .fg
        .is_some_and(|fg| fg == LIST_MARKER_FG || fg == theme::text_muted());
    if !muted_fg {
        return false;
    }
    let content = span.content.as_ref();
    let trimmed = content.trim_start_matches(' ');
    if trimmed.len() == content.len() {
        return false;
    }
    matches!(trimmed, "• " | "◦ " | "▪ ")
        || trimmed
            .strip_suffix(". ")
            .is_some_and(|num| !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn is_task_marker_span(span: &Span<'_>) -> bool {
    match span.content.as_ref() {
        "☑ " => span
            .style
            .fg
            .is_some_and(|fg| fg == TASK_CHECKED_FG || fg == theme::green()),
        "☐ " => span
            .style
            .fg
            .is_some_and(|fg| fg == TASK_UNCHECKED_FG || fg == theme::text_muted()),
        _ => false,
    }
}

pub fn wrap_line(line: Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    if max_width == 0 {
        return vec![line];
    }
    if line.width() <= max_width && !line.spans.iter().any(|span| span.content.contains('\t')) {
        return vec![line];
    }

    let mut border_len = 0usize;
    let mut border_width = 0usize;
    while let Some(span) = line.spans.get(border_len) {
        if !is_continuation_border_span(span) {
            break;
        }
        let span_width = span.width();
        if border_len + 1 >= line.spans.len() || border_width + span_width + 2 > max_width {
            break;
        }
        border_len += 1;
        border_width += span_width;
    }

    let mut prefix_len = border_len;
    let mut indent_width = 0usize;
    let mut indent_bg = line
        .spans
        .get(border_len.saturating_sub(1))
        .filter(|_| border_len > 0)
        .and_then(|span| span.style.bg);

    if let Some(marker) = line
        .spans
        .get(border_len)
        .filter(|span| is_list_marker_span(span))
    {
        let mut candidate_len = border_len + 1;
        let mut candidate_indent = marker.width();
        if let Some(task) = line
            .spans
            .get(candidate_len)
            .filter(|span| is_task_marker_span(span))
        {
            candidate_len += 1;
            candidate_indent += task.width();
        }
        if line.spans.len() > candidate_len && border_width + candidate_indent + 2 <= max_width {
            prefix_len = candidate_len;
            indent_width = candidate_indent;
            indent_bg = marker.style.bg.or(indent_bg);
        }
    } else if let Some(indent_span) = line
        .spans
        .get(border_len)
        .filter(|span| is_list_continuation_indent_span(span))
    {
        let candidate_len = border_len + 1;
        let candidate_indent = indent_span.width();
        if line.spans.len() > candidate_len && border_width + candidate_indent + 2 <= max_width {
            prefix_len = candidate_len;
            indent_width = candidate_indent;
            indent_bg = indent_span.style.bg.or(indent_bg);
        }
    }

    if prefix_len > 0 {
        let mut spans = line.spans;
        let body_spans = spans.split_off(prefix_len);
        let first_prefix = spans;
        let body_width = max_width - border_width - indent_width;
        let wrapped_body = mat::wrap_line(Line::from(body_spans), body_width);

        let mut continuation_prefix: Vec<Span<'static>> = first_prefix[..border_len].to_vec();
        if indent_width > 0 {
            continuation_prefix.push(Span::styled(
                " ".repeat(indent_width),
                list_continuation_indent_style(indent_bg),
            ));
        }

        return wrapped_body
            .into_iter()
            .enumerate()
            .map(|(idx, body_line)| {
                let mut out_spans = if idx == 0 {
                    first_prefix.clone()
                } else {
                    continuation_prefix.clone()
                };
                out_spans.extend(body_line.spans);
                Line::from(out_spans)
            })
            .collect();
    }

    mat::wrap_line(line, max_width)
}

pub fn is_rendered_table_line(line: &Line<'_>) -> bool {
    let table_border = theme::table_border_fg();
    line.spans.first().is_some_and(|span| {
        (span.style.fg == Some(TABLE_BORDER_FG) || span.style.fg == Some(table_border))
            && span
                .content
                .chars()
                .next()
                .is_some_and(|first| matches!(first, '┌' | '├' | '└' | '│'))
    })
}

pub(super) fn is_code_block_line(line: &Line<'_>) -> bool {
    line.spans.first().is_some_and(|span| {
        span.content == "▎ "
            && (span.style.fg == Some(CODE_BLOCK_BORDER_FG)
                || span.style.fg == Some(theme::code_block_border_fg())
                || span.style.bg == Some(CODE_BLOCK_BG))
    }) || line
        .spans
        .iter()
        .any(|span| span.style.bg == Some(CODE_BLOCK_BG))
}

fn replace_code_bg(style: Style, caller_bg: Option<Color>) -> Style {
    if style.bg == Some(CODE_BLOCK_BG) {
        let mut updated = style;
        updated.bg = caller_bg;
        updated
    } else {
        style
    }
}

/// Adapts `mat`'s hardcoded dark markdown chrome to the active theme and removes
/// the jagged per-line `CODE_BLOCK_BG` fill on Mermaid (`ma`) and code blocks so
/// transparent terminals and light-mode themes render cleanly.
fn restyle_markdown_line<'a>(
    line: &mut Line<'static>,
    caller_bg: Option<Color>,
    syntax_ctx: Option<(&'a SyntaxSet, &'a Theme)>,
    active_highlighter: &mut Option<HighlightLines<'a>>,
    in_blockquote: bool,
) {
    let light = theme::is_light();

    if is_code_block_line(line) {
        // Language header line emitted by `mat`: `▎ <lang>`
        if line.spans.len() == 2
            && line.spans[0].content == "▎ "
            && line.spans[1].style.fg == Some(CODE_BLOCK_LANG_FG)
        {
            let lang = line.spans[1].content.to_string();
            line.spans[0].style =
                replace_code_bg(line.spans[0].style, caller_bg).fg(theme::code_block_border_fg());
            line.spans[1].style =
                replace_code_bg(line.spans[1].style, caller_bg).fg(theme::text_muted());
            *active_highlighter = if light {
                syntax_ctx.and_then(|(ss, theme)| {
                    ss.find_syntax_by_token(&lang)
                        .map(|syn| HighlightLines::new(syn, theme))
                })
            } else {
                None
            };
            return;
        }

        // Light-mode syntax highlighting for fenced code blocks whose raw lines
        // were kept unhighlighted by `mat`.
        if light
            && let (Some(highlighter), Some((ss, _))) = (active_highlighter.as_mut(), syntax_ctx)
            && line.spans.len() >= 2
            && line.spans[0].content == "▎ "
        {
            let border_style =
                replace_code_bg(line.spans[0].style, caller_bg).fg(theme::code_block_border_fg());
            let sample_style = line.spans[1].style;
            let body_bg = if sample_style.bg == Some(CODE_BLOCK_BG) {
                caller_bg
            } else {
                sample_style.bg
            };
            let extra_modifiers = sample_style.add_modifier;
            let code_text: String = line.spans[1..]
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            let mut new_spans = vec![Span::styled("▎ ", border_style)];
            match highlighter.highlight_line(&code_text, ss) {
                Ok(ranges) => {
                    for (hl_style, text) in ranges {
                        let (r, g, b) = if body_bg.is_some() {
                            syntax::boost_fg(
                                hl_style.foreground.r,
                                hl_style.foreground.g,
                                hl_style.foreground.b,
                            )
                        } else {
                            (
                                hl_style.foreground.r,
                                hl_style.foreground.g,
                                hl_style.foreground.b,
                            )
                        };
                        let mut style = Style::default()
                            .fg(Color::Rgb(r, g, b))
                            .add_modifier(extra_modifiers);
                        if let Some(bg) = body_bg {
                            style = style.bg(bg);
                        }
                        new_spans.push(Span::styled(text.to_string(), style));
                    }
                }
                Err(_) => {
                    let mut style = Style::default()
                        .fg(theme::code_block_fg())
                        .add_modifier(extra_modifiers);
                    if let Some(bg) = body_bg {
                        style = style.bg(bg);
                    }
                    new_spans.push(Span::styled(code_text, style));
                }
            }
            line.spans = new_spans;
            return;
        }

        for (index, span) in line.spans.iter_mut().enumerate() {
            span.style = replace_code_bg(span.style, caller_bg);
            if index == 0 && span.content == "▎ " {
                span.style = span.style.fg(theme::code_block_border_fg());
            } else if span.style.fg == Some(CODE_BLOCK_FG) {
                span.style = span.style.fg(theme::code_block_fg());
            } else if span.style.fg == Some(CODE_BLOCK_LANG_FG) {
                span.style = span.style.fg(theme::text_muted());
            }
        }
        return;
    }

    *active_highlighter = None;

    let is_blockquote = in_blockquote || line.spans.first().is_some_and(is_quote_border_span);
    let is_callout_header = is_callout_header_line(line);

    for span in &mut line.spans {
        if is_callout_header
            && span.style.bg.is_none()
            && let Some(bg) = caller_bg
        {
            span.style = span.style.bg(bg);
        }

        if span.style.bg == Some(INLINE_CODE_BG) {
            span.style = span.style.bg(theme::inline_code_bg());
            if span.style.fg == Some(INLINE_CODE_FG) {
                span.style = span.style.fg(theme::inline_code_fg());
            }
            continue;
        }

        if span.style.add_modifier.contains(Modifier::BOLD) {
            let mapped_heading = match span.style.fg {
                Some(Color::Rgb(255, 255, 255))
                    if span.style.add_modifier.contains(Modifier::UNDERLINED) =>
                {
                    Some(theme::yellow())
                }
                Some(Color::Rgb(230, 237, 243)) => Some(theme::yellow()),
                Some(Color::Rgb(201, 209, 217)) => Some(theme::cyan()),
                Some(Color::Rgb(139, 148, 158)) if !is_blockquote => Some(theme::scope()),
                Some(Color::Rgb(110, 118, 129)) if !is_blockquote => Some(theme::tree_group()),
                _ => None,
            };
            if let Some(fg) = mapped_heading {
                span.style = span.style.fg(fg);
                continue;
            }
        }

        let mapped_chrome = match span.style.fg {
            Some(fg) if fg == BLOCKQUOTE_BORDER_FG => Some(theme::blockquote_border_fg()),
            Some(fg) if fg == BLOCKQUOTE_FG => Some(theme::blockquote_fg()),
            Some(fg) if fg == LINK_FG && light => Some(theme::link()),
            Some(fg) if fg == LIST_MARKER_FG || fg == TASK_UNCHECKED_FG => {
                Some(theme::text_muted())
            }
            Some(fg) if fg == TASK_CHECKED_FG => Some(theme::green()),
            Some(fg) if fg == HR_FG || fg == TABLE_BORDER_FG => Some(theme::table_border_fg()),
            Some(Color::Rgb(114, 113, 105)) if light => Some(theme::text_muted()),
            _ => None,
        };
        if let Some(fg) = mapped_chrome {
            span.style = span.style.fg(fg);
        }
    }
}

fn callout_separator_border(
    prev: &Line<'_>,
    next: &Line<'_>,
    caller_bg: Option<Color>,
) -> Option<Span<'static>> {
    let prev_style = callout_border_style(prev)?;
    let next_style = callout_border_style(next)?;
    if prev_style.fg != next_style.fg || is_callout_header_line(next) {
        return None;
    }
    let mut style = Style::default().fg(prev_style.fg?);
    let bg = if prev_style.bg == next_style.bg {
        prev_style.bg.or(caller_bg)
    } else {
        caller_bg
    };
    if let Some(bg) = bg {
        style = style.bg(bg);
    }
    Some(Span::styled("▎ ", style))
}

fn fill_callout_separator_borders(lines: &mut [Line<'static>], caller_bg: Option<Color>) {
    for idx in 1..lines.len().saturating_sub(1) {
        if !is_blank_line(&lines[idx]) {
            continue;
        }
        if let Some(border) = callout_separator_border(&lines[idx - 1], &lines[idx + 1], caller_bg)
        {
            lines[idx] = Line::from(border);
        }
    }
}

fn fill_callout_block_separator_borders(blocks: &mut [ContentBlock], caller_bg: Option<Color>) {
    for idx in 1..blocks.len().saturating_sub(1) {
        let ContentBlock::Text(line) = &blocks[idx] else {
            continue;
        };
        if !is_blank_line(line) {
            continue;
        }
        let (ContentBlock::Text(prev), ContentBlock::Text(next)) =
            (&blocks[idx - 1], &blocks[idx + 1])
        else {
            continue;
        };
        if let Some(border) = callout_separator_border(prev, next, caller_bg) {
            blocks[idx] = ContentBlock::Text(Line::from(border));
        }
    }
}

pub(super) fn restyle_markdown_lines(
    lines: &mut [Line<'static>],
    caller_bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    in_blockquote: bool,
) {
    let mut active_highlighter = None;
    for line in lines.iter_mut() {
        restyle_markdown_line(
            line,
            caller_bg,
            syntax_ctx,
            &mut active_highlighter,
            in_blockquote,
        );
    }
    fill_callout_separator_borders(lines, caller_bg);
}

pub(super) fn restyle_markdown_blocks(
    blocks: &mut [ContentBlock],
    caller_bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    in_blockquote: bool,
) {
    let mut active_highlighter = None;
    for block in blocks.iter_mut() {
        match block {
            ContentBlock::Text(line) => {
                restyle_markdown_line(
                    line,
                    caller_bg,
                    syntax_ctx,
                    &mut active_highlighter,
                    in_blockquote,
                );
            }
            ContentBlock::Table(table) => {
                active_highlighter = None;
                for row in &mut table.rows {
                    for cell in row {
                        restyle_markdown_blocks(
                            &mut cell.content,
                            caller_bg,
                            syntax_ctx,
                            in_blockquote,
                        );
                    }
                }
            }
            _ => {
                active_highlighter = None;
            }
        }
    }
    fill_callout_block_separator_borders(blocks, caller_bg);
}

/// Replaces numeric character references such as `&#x1b;` that the markdown
/// parser would decode into terminal control characters.
fn strip_control_char_references(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("&#") {
        out.push_str(&rest[..start]);
        let candidate = &rest[start + 2..];
        let decoded = candidate.split_once(';').and_then(|(digits, _)| {
            let code = match digits.strip_prefix(['x', 'X']) {
                Some(hex) if (1..=6).contains(&hex.len()) => u32::from_str_radix(hex, 16).ok(),
                None if (1..=7).contains(&digits.len()) => digits.parse().ok(),
                _ => None,
            }?;
            Some((digits.len(), char::from_u32(code)?))
        });
        match decoded {
            Some((len, c)) if c.is_control() && c != '\n' && c != '\t' => {
                out.push('\u{FFFD}');
                rest = &candidate[len + 1..];
            }
            _ => {
                out.push_str("&#");
                rest = candidate;
            }
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn set_repo_base_url(url: &str) {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if state.repo_base_url != url {
            state.repo_base_url = url.to_owned();
            state.pr_titles.clear();
            state.requested_pr_titles.clear();
            state.pr_title_fetch_queue.clear();
            state.clear_documents();
        }
    });
}

pub(crate) fn drain_pr_title_fetch_queue() -> Vec<PrTitleFetchBatch> {
    STATE.with(|state| {
        group_pr_references(std::mem::take(&mut state.borrow_mut().pr_title_fetch_queue))
    })
}

pub(crate) fn cache_pr_titles(owner: &str, repo: &str, titles: Vec<(u64, String)>) -> bool {
    STATE.with(|state| state.borrow_mut().cache_pr_titles(owner, repo, titles))
}

pub(crate) fn set_mermaid_width(width: u16) {
    STATE.with(|state| state.borrow_mut().width = width);
}

pub(crate) fn with_mermaid_width<T>(width: u16, render: impl FnOnce() -> T) -> T {
    struct WidthReset(u16);
    impl Drop for WidthReset {
        fn drop(&mut self) {
            set_mermaid_width(self.0);
        }
    }
    let previous = STATE.with(|state| std::mem::replace(&mut state.borrow_mut().width, width));
    let _reset = WidthReset(previous);
    render()
}

pub(crate) fn begin_frame_links() {
    STATE.with(|state| state.borrow_mut().frame_links.clear());
}

pub(crate) fn take_frame_links() -> Vec<(String, String)> {
    STATE.with(|state| std::mem::take(&mut state.borrow_mut().frame_links))
}

fn extract_markdown_link_labels(markdown: &str) -> Vec<(String, String)> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

    let mut links = Vec::new();
    let mut in_link = false;
    let mut current_url = String::new();
    let mut current_label = String::new();

    for event in Parser::new_ext(markdown, Options::all()) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                in_link = true;
                current_url = dest_url.to_string();
                current_label.clear();
            }
            Event::Text(text) if in_link => {
                current_label.push_str(&replace_emoji_shortcodes(text.as_ref()));
            }
            Event::Code(code) if in_link => {
                current_label.push_str(code.as_ref());
            }
            Event::End(TagEnd::Link) => {
                in_link = false;
                let label = current_label.trim();
                if !current_url.is_empty() && !label.is_empty() {
                    links.push((label.to_string(), std::mem::take(&mut current_url)));
                } else {
                    current_url.clear();
                }
                current_label.clear();
            }
            _ => {}
        }
    }
    links
}

pub(crate) fn markdown_to_lines(
    text: &str,
    base_fg: Color,
    bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
) -> Vec<Line<'static>> {
    markdown_to_lines_with_highlights(text, base_fg, bg, syntax_ctx, &[], Style::default())
}

pub(crate) fn markdown_to_lines_with_highlights(
    text: &str,
    base_fg: Color,
    bg: Option<Color>,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    highlighted_lines: &[RangeInclusive<u64>],
    highlight_style: Style,
) -> Vec<Line<'static>> {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let (lines, links) = state.render_lines(
            text,
            base_fg,
            bg,
            syntax_ctx,
            highlighted_lines,
            highlight_style,
        );
        state.record_frame_links(&links);
        lines
    })
}

pub(crate) fn cached_markdown_to_lines(
    text: &str,
    base_fg: Color,
    bg: Option<Color>,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
) -> Vec<Line<'static>> {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let key = state.cache_key(text, base_fg, bg, comments_version, syntax_ctx);
        if let Some((cached, links)) = state.lines.get(&key).cloned() {
            state.record_frame_links(&links);
            return cached;
        }
        let (lines, links) =
            state.render_lines(text, base_fg, bg, syntax_ctx, &[], Style::default());
        state.record_frame_links(&links);
        if state.lines.len() >= CACHE_CAPACITY {
            state.lines.clear();
        }
        state.lines.insert(key, (lines.clone(), links));
        lines
    })
}

pub(crate) fn cached_markdown_to_content_blocks(
    text: &str,
    base_fg: Color,
    bg: Option<Color>,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
) -> Vec<ContentBlock> {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let key = state.cache_key(text, base_fg, bg, comments_version, syntax_ctx);
        if let Some((cached, links)) = state.blocks.get(&key).cloned() {
            state.record_frame_links(&links);
            return cached;
        }
        let (blocks, links) = state.render_blocks(text, base_fg, bg, syntax_ctx);
        state.record_frame_links(&links);
        if state.blocks.len() >= CACHE_CAPACITY {
            state.blocks.clear();
        }
        state.blocks.insert(key, (blocks.clone(), links));
        blocks
    })
}

pub(crate) fn markdown_line_count(text: &str, wrap_width: usize) -> usize {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let key = (
            crate::app::hash_str(text),
            text.len(),
            wrap_width,
            state.width,
        );
        if let Some(&cached) = state.line_counts.get(&key) {
            return cached;
        }
        let markdown = state.prepare_markdown(text);
        let options = RenderOptions {
            width: usize::from(state.width),
            ..RenderOptions::default()
        };
        let count = state
            .renderer
            .estimate_line_count(&markdown, wrap_width, &options);
        if state.line_counts.len() >= CACHE_CAPACITY {
            state.line_counts.clear();
        }
        state.line_counts.insert(key, count);
        count
    })
}

#[cfg(test)]
mod adapter_tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn quint_files_are_detected_and_highlighted() {
        let syntaxes = syntax::syntax_set();
        let quint = syntax::find_syntax("spec/counter.qnt", syntaxes);
        assert_eq!(quint.name, "Quint");
        assert_eq!(
            syntaxes.find_syntax_by_token("quint").unwrap().name,
            "Quint"
        );
        let theme = syntax::default_theme();
        let mut highlighter = syntect::easy::HighlightLines::new(quint, &theme);
        let plain = theme.settings.foreground.unwrap();
        for source in ["module", "action", "int", "42", "\"hello\"", "// comment"] {
            let spans = highlighter.highlight_line(source, syntaxes).unwrap();
            assert!(
                spans.iter().any(|(style, _)| style.foreground != plain),
                "{source}"
            );
        }
    }

    #[test]
    fn quint_block_comments_preserve_state_and_end_before_code() {
        let syntaxes = syntax::syntax_set();
        let theme = syntax::default_theme();
        let mut highlighter = syntect::easy::HighlightLines::new(
            syntax::find_syntax("counter.qnt", syntaxes),
            &theme,
        );
        let comment = highlighter.highlight_line("/* comment", syntaxes).unwrap()[0].0;
        assert_ne!(comment.foreground, theme.settings.foreground.unwrap());
        let spans = highlighter
            .highlight_line("module inside comment", syntaxes)
            .unwrap();
        assert!(spans.iter().all(|(style, _)| *style == comment));
        let spans = highlighter
            .highlight_line("*/ action step = true", syntaxes)
            .unwrap();
        assert!(
            spans
                .iter()
                .any(|(style, text)| text.contains("action") && *style != comment)
        );
    }

    #[test]
    fn quint_markdown_fences_use_the_registered_syntax() {
        let theme = syntax::default_theme();
        for language in ["quint", "qnt"] {
            let lines = markdown_to_lines(
                &format!("```{language}\nmodule counter {{}}\n```"),
                Color::White,
                None,
                Some((syntax::syntax_set(), &theme)),
            );
            assert!(lines.iter().flat_map(|line| &line.spans).any(|span| {
                span.content.contains("module") && span.style.fg == Some(Color::Rgb(255, 123, 114))
            }));
        }
    }

    #[test]
    fn tla_files_are_detected_and_highlighted() {
        let syntaxes = syntax::syntax_set();
        let tla = syntax::find_syntax("spec/Mutex.tla", syntaxes);
        assert_eq!(tla.name, "TLA+");
        for token in ["tla", "tlaplus", "tla+", "TLA+"] {
            assert_eq!(
                syntaxes
                    .find_syntax_by_token(token)
                    .unwrap_or_else(|| panic!("missing syntax token {token}"))
                    .name,
                "TLA+"
            );
        }
        let theme = syntax::default_theme();
        let mut highlighter = syntect::easy::HighlightLines::new(tla, &theme);
        let plain = theme.settings.foreground.unwrap();
        for source in [
            "---- MODULE Mutex ----",
            "EXTENDS Naturals, Sequences",
            "VARIABLES x, y",
            "Init == x = 0",
            "Next == x' = x + 1 /\\ UNCHANGED y",
            "Fair == WF_vars(Next)",
            "\\A n \\in 1..10 : n \\in Nat",
            "42",
            "\\b1010",
            "\\o755",
            "\\hFF",
            "\"hello \\\"world\\\"\"",
            "\\* line comment",
            "====",
        ] {
            let spans = highlighter.highlight_line(source, syntaxes).unwrap();
            assert!(
                spans.iter().any(|(style, _)| style.foreground != plain),
                "{source}"
            );
        }

        // Verify octal literal vs sequence concatenation operator `\o`
        let octal_spans = highlighter.highlight_line("\\o755", syntaxes).unwrap();
        let concat_spans = highlighter.highlight_line("s \\o t", syntaxes).unwrap();
        let octal_color = octal_spans[0].0.foreground;
        let concat_color = concat_spans
            .iter()
            .find(|(_, text)| text.contains("\\o"))
            .unwrap()
            .0
            .foreground;
        assert_ne!(octal_color, plain);
        assert_ne!(concat_color, plain);
        assert_ne!(octal_color, concat_color);

        // Verify range `1..10` highlights endpoints as numbers and `..` as operator
        let range_spans = highlighter.highlight_line("1..10", syntaxes).unwrap();
        let numeric_fg = syntect::highlighting::Color {
            r: 255,
            g: 166,
            b: 87,
            a: 255,
        };
        let keyword_fg = syntect::highlighting::Color {
            r: 255,
            g: 123,
            b: 114,
            a: 255,
        };
        assert!(
            range_spans
                .iter()
                .any(|(style, text)| *text == "1" && style.foreground == numeric_fg),
            "{range_spans:?}"
        );
        assert!(
            range_spans
                .iter()
                .any(|(style, text)| *text == ".." && style.foreground == keyword_fg),
            "{range_spans:?}"
        );
        assert!(
            range_spans
                .iter()
                .any(|(style, text)| *text == "10" && style.foreground == numeric_fg),
            "{range_spans:?}"
        );

        // Verify trailing line comment on module header
        let header_spans = highlighter
            .highlight_line("---- MODULE Mutex ---- \\* spec", syntaxes)
            .unwrap();
        assert!(
            header_spans
                .iter()
                .any(|(style, text)| text.contains("MODULE") && style.foreground == keyword_fg),
            "{header_spans:?}"
        );
        assert!(
            header_spans
                .iter()
                .any(|(style, text)| text.contains("\\* spec") && style.foreground != plain),
            "{header_spans:?}"
        );
    }

    #[test]
    fn tla_block_comments_preserve_state_and_support_nesting() {
        let syntaxes = syntax::syntax_set();
        let theme = syntax::default_theme();
        let mut highlighter =
            syntect::easy::HighlightLines::new(syntax::find_syntax("Mutex.tla", syntaxes), &theme);
        let comment = highlighter
            .highlight_line("(* outer comment", syntaxes)
            .unwrap()[0]
            .0;
        assert_ne!(comment.foreground, theme.settings.foreground.unwrap());

        let spans = highlighter
            .highlight_line("MODULE inside (* nested", syntaxes)
            .unwrap();
        assert!(spans.iter().all(|(style, _)| *style == comment));

        let spans = highlighter
            .highlight_line("*) still inside outer comment", syntaxes)
            .unwrap();
        assert!(spans.iter().all(|(style, _)| *style == comment));

        let spans = highlighter
            .highlight_line("*) Init == TRUE", syntaxes)
            .unwrap();
        assert!(
            spans
                .iter()
                .any(|(style, text)| text.contains("Init") && *style != comment)
        );
    }

    #[test]
    fn tla_pluscal_blocks_highlight_algorithm_code_and_exit_at_comment_end() {
        let syntaxes = syntax::syntax_set();
        let theme = syntax::default_theme();
        let mut highlighter = syntect::easy::HighlightLines::new(
            syntax::find_syntax("Transfer.tla", syntaxes),
            &theme,
        );
        let comment = highlighter
            .highlight_line("(* comment *)", syntaxes)
            .unwrap()[0]
            .0;
        let keyword_fg = syntect::highlighting::Color {
            r: 255,
            g: 123,
            b: 114,
            a: 255,
        };
        let entity_fg = syntect::highlighting::Color {
            r: 210,
            g: 168,
            b: 255,
            a: 255,
        };

        let header = highlighter
            .highlight_line("(* --algorithm Transfer", syntaxes)
            .unwrap();
        assert!(
            header
                .iter()
                .any(|(style, text)| text.contains("--algorithm") && style.foreground == keyword_fg),
            "{header:?}"
        );

        let vars = highlighter
            .highlight_line("variables x = 0;", syntaxes)
            .unwrap();
        assert!(
            vars.iter()
                .any(|(style, text)| text.contains("variables") && style.foreground == keyword_fg),
            "{vars:?}"
        );

        let label = highlighter.highlight_line("Step:", syntaxes).unwrap();
        assert!(
            label
                .iter()
                .any(|(style, text)| text.contains("Step") && style.foreground == entity_fg),
            "{label:?}"
        );

        let assign = highlighter
            .highlight_line("  x := x + 1;", syntaxes)
            .unwrap();
        assert!(
            assign
                .iter()
                .any(|(style, text)| text.contains(":=") && style.foreground == keyword_fg),
            "{assign:?}"
        );

        let end = highlighter
            .highlight_line("end algorithm; *)", syntaxes)
            .unwrap();
        assert!(
            end.iter()
                .any(|(style, text)| text.contains("end") && style.foreground == keyword_fg),
            "{end:?}"
        );

        // Next line is back in normal TLA+ mode, not stuck in comment or PlusCal
        let after = highlighter
            .highlight_line("Init == x = 0", syntaxes)
            .unwrap();
        assert!(
            after
                .iter()
                .any(|(style, text)| text.contains("Init") && *style != comment),
            "{after:?}"
        );

        // Also works when `(*` is on its own line before `--fair algorithm`
        let _ = highlighter.highlight_line("(*", syntaxes).unwrap();
        let fair_header = highlighter
            .highlight_line("--fair algorithm Mutex", syntaxes)
            .unwrap();
        assert!(
            fair_header.iter().any(|(style, text)| {
                text.contains("--fair algorithm") && style.foreground == keyword_fg
            }),
            "{fair_header:?}"
        );
        let _ = highlighter
            .highlight_line("end algorithm; *)", syntaxes)
            .unwrap();
    }

    #[test]
    fn tla_markdown_fences_use_the_registered_syntax() {
        let theme = syntax::default_theme();
        for language in ["tla", "tlaplus", "tla+", "TLA+"] {
            let lines = markdown_to_lines(
                &format!("```{language}\nEXTENDS Naturals\nInit == x = 0\n```"),
                Color::White,
                None,
                Some((syntax::syntax_set(), &theme)),
            );
            assert!(
                lines.iter().flat_map(|line| &line.spans).any(|span| {
                    span.content.contains("EXTENDS")
                        && span.style.fg == Some(Color::Rgb(255, 123, 114))
                }),
                "language={language} lines={lines:?}"
            );
        }
    }

    #[test]
    fn render_neutralizes_terminal_control_chars() {
        for text in [
            "title \x1b]52;c;SGVsbG8=\x07 \u{9b}2J",
            "title &#x1b;]52;c;SGVsbG8=&#7; &#155;2J",
            "```\n\x1b]0;x\x07\n```",
        ] {
            let lines = markdown_to_lines(text, Color::Reset, None, None);
            assert!(
                lines
                    .iter()
                    .flat_map(|line| &line.spans)
                    .all(|span| !span.content.contains(char::is_control)),
                "{text:?} -> {lines:?}"
            );
        }
        let printable = markdown_to_lines("&#169; &#x41; &#", Color::Reset, None, None);
        let rendered: String = printable[0].spans.iter().map(|s| &*s.content).collect();
        assert_eq!(rendered, "© A &#");
    }

    #[test]
    fn cached_render_distinguishes_foreground_and_background_colors() {
        let text = "cache color fixture";
        let _ = cached_markdown_to_lines(text, Color::Red, Some(Color::Rgb(1, 2, 3)), 713, None);
        let lines =
            cached_markdown_to_lines(text, Color::Blue, Some(Color::Rgb(4, 5, 6)), 713, None);
        let span = &lines[0].spans[0];
        assert_eq!(span.style.fg, Some(Color::Blue));
        assert_eq!(span.style.bg, Some(Color::Rgb(4, 5, 6)));
    }

    #[test]
    fn mermaid_subgraph_endpoints_render_without_panicking() {
        for direction in ["TD", "LR"] {
            for edge in ["deploy ==> pages[Pages]", "pages[Pages] ==> deploy"] {
                let markdown = format!(
                    "```mermaid\ngraph {direction}\nsubgraph deploy[Deployment]\nworker[Worker]\nend\n{edge}\n```"
                );
                for width in [16, 40, 80] {
                    let lines = with_mermaid_width(width, || {
                        markdown_to_lines(&markdown, Color::White, None, None)
                    });
                    assert!(!lines.is_empty());
                    if width >= 40 {
                        let rendered = lines
                            .iter()
                            .flat_map(|line| &line.spans)
                            .map(|span| span.content.as_ref())
                            .collect::<String>();
                        assert!(rendered.contains("Worker"), "{rendered}");
                        assert!(rendered.contains("Pages"), "{rendered}");
                        assert!(rendered.contains("Deployment"), "{rendered}");
                    }
                }
            }
        }
    }

    #[test]
    fn changing_repository_invalidates_cached_issue_reference_styles() {
        set_repo_base_url("");
        let _ = cached_markdown_to_lines("cached issue #713", Color::White, None, 714, None);
        set_repo_base_url("https://github.com/owner/repo");
        let lines = cached_markdown_to_lines("cached issue #713", Color::White, None, 714, None);
        assert!(
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| { span.content == "#713" && span.style.fg == Some(LINK_FG) })
        );
        set_repo_base_url("");
    }

    #[test]
    fn fetched_pr_title_invalidates_cached_markdown_and_replaces_issue_reference() {
        set_repo_base_url("https://github.com/acme/rocket");
        let markdown = "#42";
        let before = cached_markdown_to_lines(markdown, Color::White, None, 715, None);
        assert!(
            before
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| span.content == "#42")
        );

        assert_eq!(
            drain_pr_title_fetch_queue(),
            vec![PrTitleFetchBatch {
                owner: "acme".to_string(),
                repo: "rocket".to_string(),
                numbers: vec![42],
            }]
        );
        assert!(cache_pr_titles(
            "acme",
            "rocket",
            vec![(42, "Improve input handling".to_string())]
        ));

        let after = cached_markdown_to_lines(markdown, Color::White, None, 715, None);
        assert!(after.iter().flat_map(|line| &line.spans).any(|span| {
            span.content == "#42 Improve input handling" && span.style.fg == Some(LINK_FG)
        }));
        set_repo_base_url("");
    }

    #[test]
    fn fetched_pr_title_preserves_explicit_markdown_link_syntax() {
        set_repo_base_url("https://github.com/acme/rocket");
        assert!(cache_pr_titles(
            "acme",
            "rocket",
            vec![(42, "Improve input handling".to_string())]
        ));

        begin_frame_links();
        let markdown = "See [custom PR link](https://github.com/acme/rocket/pull/42/files)";
        let lines = cached_markdown_to_lines(markdown, Color::White, None, 718, None);
        let rendered: String = lines
            .iter()
            .flat_map(|line| &line.spans)
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(rendered, "See custom PR link");
        assert!(
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| span.content == "custom PR link" && span.style.fg == Some(LINK_FG))
        );
        assert_eq!(
            take_frame_links(),
            vec![(
                "custom PR link".to_string(),
                "https://github.com/acme/rocket/pull/42/files".to_string()
            )]
        );
        set_repo_base_url("");
    }

    #[test]
    fn markdown_headings_use_distinct_accent_colors_without_recoloring_body_or_blockquotes() {
        let md = "# Title\n\n## What\n\n### Details\n\nBody text\n\n> **Quoted bold**\n";
        let lines = cached_markdown_to_lines(md, crate::ui::theme::white(), None, 716, None);
        let span_fg = |needle: &str| {
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .find(|span| span.content.contains(needle))
                .and_then(|span| span.style.fg)
        };

        assert_eq!(span_fg("Title"), Some(crate::ui::theme::yellow()));
        assert_eq!(span_fg("What"), Some(crate::ui::theme::yellow()));
        assert_eq!(span_fg("Details"), Some(crate::ui::theme::cyan()));
        assert_eq!(span_fg("Body text"), Some(crate::ui::theme::white()));
        assert_eq!(span_fg("Quoted bold"), Some(BLOCKQUOTE_FG));
    }

    #[test]
    fn mermaid_and_code_blocks_omit_opaque_code_block_bg_and_adapt_to_light_mode() {
        let md = "```mermaid\nsequenceDiagram\n  A->>B: hello\n```\n\nInline `CODE` text\n\n```rust\nfn main() {}\n```";
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            theme::with_mode(mode, || {
                let syntax_theme = syntax::default_theme_for_mode(mode);
                let lines = with_mermaid_width(80, || {
                    markdown_to_lines(
                        md,
                        theme::white(),
                        None,
                        Some((syntax::syntax_set(), &syntax_theme)),
                    )
                });
                // Mermaid and fenced code lines must not carry mat's hardcoded opaque dark bg.
                for line in &lines {
                    for span in &line.spans {
                        assert_ne!(
                            span.style.bg,
                            Some(CODE_BLOCK_BG),
                            "mode={mode:?} span={span:?}"
                        );
                    }
                }
                let mermaid_span = lines
                    .iter()
                    .flat_map(|line| &line.spans)
                    .find(|span| span.content.contains("hello"))
                    .expect("mermaid output");
                assert_eq!(mermaid_span.style.bg, None);
                assert_eq!(mermaid_span.style.fg, Some(theme::code_block_fg()));

                let inline_span = lines
                    .iter()
                    .flat_map(|line| &line.spans)
                    .find(|span| span.content.contains("CODE"))
                    .expect("inline code");
                assert_eq!(inline_span.style.bg, Some(theme::inline_code_bg()));
                assert_eq!(inline_span.style.fg, Some(theme::inline_code_fg()));

                let kw_span = lines
                    .iter()
                    .flat_map(|line| &line.spans)
                    .find(|span| span.content == "fn")
                    .expect("rust keyword");
                assert_eq!(kw_span.style.bg, None);
                if mode == ThemeMode::Light {
                    assert_eq!(kw_span.style.fg, Some(Color::Rgb(207, 34, 46)));
                }
            });
        }
    }

    #[test]
    fn cached_markdown_separates_dark_and_light_mode_entries() {
        let md = "Inline `TOKEN`";
        let dark_lines = theme::with_mode(ThemeMode::Dark, || {
            cached_markdown_to_lines(md, theme::white(), None, 717, None)
        });
        let light_lines = theme::with_mode(ThemeMode::Light, || {
            cached_markdown_to_lines(md, theme::white(), None, 717, None)
        });
        let find_bg = |lines: &[Line<'_>]| {
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .find(|span| span.content.contains("TOKEN"))
                .and_then(|span| span.style.bg)
        };
        assert_ne!(find_bg(&dark_lines), find_bg(&light_lines));
    }

    #[test]
    fn markdown_table_with_html_img_tags_keeps_images_inside_table_cells() {
        let md = concat!(
            "| | Before | After |\n",
            "| --- | --- | --- |\n",
            "| 登録 | <img width=\"800\" height=\"600\" alt=\"before-create\" src=\"https://github.com/user-attachments/assets/11111111-1111-1111-1111-111111111111\" /> | <img width=\"800\" height=\"600\" alt=\"after-create\" src=\"https://github.com/user-attachments/assets/22222222-2222-2222-2222-222222222222\" /> |\n",
            "| 編集 | <img width=\"800\" alt=\"before-edit\" src=\"https://github.com/user-attachments/assets/33333333-3333-3333-3333-333333333333\"> | <img src='https://github.com/user-attachments/assets/44444444-4444-4444-4444-444444444444'> |\n",
        );
        let blocks = cached_markdown_to_content_blocks(md, Color::White, None, 901, None);
        assert!(
            !blocks
                .iter()
                .any(|block| matches!(block, ContentBlock::Image { .. })),
            "table images must not leak outside the table: {blocks:?}"
        );
        let table = blocks
            .iter()
            .find_map(|block| match block {
                ContentBlock::Table(table) => Some(table),
                _ => None,
            })
            .expect("expected ContentBlock::Table");
        assert_eq!(table.rows.len(), 3);
        assert!(matches!(
            table.rows[1][1].content.as_slice(),
            [ContentBlock::Image { url, alt }]
                if url == "https://github.com/user-attachments/assets/11111111-1111-1111-1111-111111111111"
                    && alt == "before-create"
        ));
        assert!(matches!(
            table.rows[1][2].content.as_slice(),
            [ContentBlock::Image { url, alt }]
                if url == "https://github.com/user-attachments/assets/22222222-2222-2222-2222-222222222222"
                    && alt == "after-create"
        ));
        assert!(matches!(
            table.rows[2][1].content.as_slice(),
            [ContentBlock::Image { url, alt }]
                if url == "https://github.com/user-attachments/assets/33333333-3333-3333-3333-333333333333"
                    && alt == "before-edit"
        ));
        assert!(matches!(
            table.rows[2][2].content.as_slice(),
            [ContentBlock::Image { url, alt }]
                if url == "https://github.com/user-attachments/assets/44444444-4444-4444-4444-444444444444"
                    && alt.is_empty()
        ));
    }

    #[test]
    fn markdown_table_with_raw_and_linked_media_keeps_images_inside_table_cells() {
        let md = concat!(
            "| Case | Before | After |\n",
            "| --- | --- | --- |\n",
            "| Bare | https://github.com/user-attachments/assets/aaaa | https://example.com/after.png |\n",
            "| Autolink | <https://github.com/user-attachments/assets/bbbb> | [After](https://example.com/after2.png) |\n",
            "| LinkedImg | [![Before](https://example.com/thumb.png)](https://example.com/full.png) | [<img src=\"https://example.com/inline.png\" alt=\"Inline\" />](https://example.com/inline.png) |\n",
        );
        let blocks = cached_markdown_to_content_blocks(md, Color::White, None, 902, None);
        assert!(
            !blocks
                .iter()
                .any(|block| matches!(block, ContentBlock::Image { .. })),
            "table images must not leak outside the table: {blocks:?}"
        );
        let table = blocks
            .iter()
            .find_map(|block| match block {
                ContentBlock::Table(table) => Some(table),
                _ => None,
            })
            .expect("expected ContentBlock::Table");
        assert_eq!(table.rows.len(), 4);
        assert!(matches!(
            table.rows[1][1].content.as_slice(),
            [ContentBlock::Image { url, .. }] if url == "https://github.com/user-attachments/assets/aaaa"
        ));
        assert!(matches!(
            table.rows[1][2].content.as_slice(),
            [ContentBlock::Image { url, .. }] if url == "https://example.com/after.png"
        ));
        assert!(matches!(
            table.rows[2][1].content.as_slice(),
            [ContentBlock::Image { url, .. }] if url == "https://github.com/user-attachments/assets/bbbb"
        ));
        assert!(matches!(
            table.rows[2][2].content.as_slice(),
            [ContentBlock::Image { url, alt }] if url == "https://example.com/after2.png" && alt == "After"
        ));
        assert!(matches!(
            table.rows[3][1].content.as_slice(),
            [ContentBlock::Image { url, alt }] if url == "https://example.com/thumb.png" && alt == "Before"
        ));
        assert!(matches!(
            table.rows[3][2].content.as_slice(),
            [ContentBlock::Image { url, alt }] if url == "https://example.com/inline.png" && alt == "Inline"
        ));
    }

    #[test]
    fn html_table_with_markdown_images_keeps_images_inside_table_cells() {
        let md = concat!(
            "<table>\n",
            "<tr><th>Before</th><th>After</th></tr>\n",
            "<tr>\n",
            "<td>\n\n",
            "![Before](https://example.com/before.png)\n\n",
            "</td>\n",
            "<td>![After](https://example.com/after.png)</td>\n",
            "</tr>\n",
            "</table>\n",
        );
        let blocks = cached_markdown_to_content_blocks(md, Color::White, None, 903, None);
        assert!(
            !blocks
                .iter()
                .any(|block| matches!(block, ContentBlock::Image { .. })),
            "HTML table markdown images must not leak outside the table: {blocks:?}"
        );
        let table = blocks
            .iter()
            .find_map(|block| match block {
                ContentBlock::Table(table) => Some(table),
                _ => None,
            })
            .expect("expected ContentBlock::Table");
        assert_eq!(table.rows.len(), 2);
        assert!(
            table.rows[1][0].content.iter().any(|block| matches!(
                block,
                ContentBlock::Image { url, alt }
                    if url == "https://example.com/before.png" && alt == "Before"
            )),
            "cell (1, 0) = {:?}",
            table.rows[1][0].content
        );
        assert!(
            table.rows[1][1].content.iter().any(|block| matches!(
                block,
                ContentBlock::Image { url, alt }
                    if url == "https://example.com/after.png" && alt == "After"
            )),
            "cell (1, 1) = {:?}",
            table.rows[1][1].content
        );
    }

    #[test]
    fn callout_keeps_continuous_border_across_paragraphs_and_lists_without_merging_adjacent_callouts()
     {
        let important_fg = Color::Rgb(130, 80, 223);
        let bg = Some(Color::Rgb(18, 22, 30));
        let md = concat!(
            "> [!IMPORTANT]\n",
            "> **マージの前に要確認**\n",
            ">\n",
            "> - item 1\n",
            "> - item 2\n",
            ">\n",
            "> マージすると dev に反映されます\n",
            "\n",
            "> [!IMPORTANT]\n",
            "> Second callout\n",
            "\n",
            "Outside text\n",
        );

        let lines = markdown_to_lines(md, theme::white(), bg, None);
        let first_end = lines
            .iter()
            .position(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("マージすると"))
            })
            .expect("first callout end");
        for (idx, line) in lines[..=first_end].iter().enumerate() {
            let first = line
                .spans
                .first()
                .unwrap_or_else(|| panic!("row {idx} has no border span: {lines:?}"));
            assert_eq!(first.content.as_ref(), "▎ ", "row {idx}: {line:?}");
            assert_eq!(first.style.fg, Some(important_fg), "row {idx}: {line:?}");
            assert_eq!(first.style.bg, bg, "row {idx}: {line:?}");
        }

        // Bold text inside a callout stays blockquote-colored instead of heading-colored.
        let bold_span = lines
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains("マージの前に要確認"))
            .expect("bold callout text");
        assert_eq!(bold_span.style.fg, Some(theme::blockquote_fg()));

        // Separator between two consecutive [!IMPORTANT] callouts stays borderless.
        let between_callouts = &lines[first_end + 1];
        assert!(
            between_callouts
                .spans
                .iter()
                .all(|span| span.content.is_empty()),
            "expected empty separator between callouts: {between_callouts:?}"
        );

        // Second callout also has a continuous border between its header and body.
        let second_start = first_end + 2;
        let second_end = lines
            .iter()
            .position(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("Second callout"))
            })
            .expect("second callout body");
        for (idx, line) in lines[second_start..=second_end].iter().enumerate() {
            let first = line
                .spans
                .first()
                .unwrap_or_else(|| panic!("second callout row {idx} missing border: {line:?}"));
            assert_eq!(first.content.as_ref(), "▎ ");
            assert_eq!(first.style.fg, Some(important_fg));
            assert_eq!(first.style.bg, bg);
        }

        // Separator before plain text after the callout stays borderless.
        let before_outside = &lines[second_end + 1];
        assert!(
            before_outside
                .spans
                .iter()
                .all(|span| span.content.is_empty()),
            "expected empty separator after callout: {before_outside:?}"
        );

        // ContentBlock rendering applies the same continuous border logic.
        let blocks = cached_markdown_to_content_blocks(md, theme::white(), bg, 904, None);
        let block_lines: Vec<&Line<'static>> = blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text(line) => Some(line),
                _ => None,
            })
            .collect();
        let block_first_end = block_lines
            .iter()
            .position(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("マージすると"))
            })
            .expect("first callout end in blocks");
        for (idx, line) in block_lines[..=block_first_end].iter().enumerate() {
            let first = line
                .spans
                .first()
                .unwrap_or_else(|| panic!("block row {idx} missing border: {line:?}"));
            assert_eq!(first.content.as_ref(), "▎ ", "block row {idx}: {line:?}");
            assert_eq!(
                first.style.fg,
                Some(important_fg),
                "block row {idx}: {line:?}"
            );
            assert_eq!(first.style.bg, bg, "block row {idx}: {line:?}");
        }
    }

    #[test]
    fn wrap_line_preserves_callout_border_and_list_hanging_indent() {
        let important_fg = Color::Rgb(130, 80, 223);
        let md = concat!(
            "> [!IMPORTANT]\n",
            "> マージの前に要確認の長い説明文がここに続きます\n",
            ">\n",
            "> - [feat(router)](https://example.com) 課題番号 (`ISSUE-12345`) を、`tracker` に登録する\n",
            ">   - ネストされた項目が長く続いて折り返されます\n",
            "> 1. 番号付きリストの長い項目も折り返されます\n",
            "> - [ ] タスクリストの長い項目も折り返されます\n",
        );
        let lines = markdown_to_lines(md, theme::white(), None, None);

        // Paragraph inside callout: every wrapped row keeps the purple border.
        let para_line = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("マージの前に要確認"))
            })
            .cloned()
            .expect("callout paragraph");
        let wrapped_para = wrap_line(para_line, 24);
        assert!(
            wrapped_para.len() >= 2,
            "expected paragraph wrap: {wrapped_para:?}"
        );
        for row in &wrapped_para {
            assert!(row.width() <= 24, "row exceeded width: {row:?}");
            assert_eq!(row.spans[0].content.as_ref(), "▎ ");
            assert_eq!(row.spans[0].style.fg, Some(important_fg));
        }

        // Unordered list item inside callout: continuation rows keep `▎ ` + 4-space hanging indent.
        let bullet_line = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("feat(router)"))
            })
            .cloned()
            .expect("callout bullet");
        let wrapped_bullet = wrap_line(bullet_line, 30);
        assert!(
            wrapped_bullet.len() >= 2,
            "expected bullet wrap: {wrapped_bullet:?}"
        );
        for (idx, row) in wrapped_bullet.iter().enumerate() {
            assert!(row.width() <= 30, "row {idx} exceeded width: {row:?}");
            assert_eq!(row.spans[0].content.as_ref(), "▎ ", "row {idx}: {row:?}");
            assert_eq!(
                row.spans[0].style.fg,
                Some(important_fg),
                "row {idx}: {row:?}"
            );
            if idx > 0 {
                assert_eq!(row.spans[1].content.as_ref(), "    ", "row {idx}: {row:?}");
            }
        }

        // Nested list item inside callout: continuation rows keep `▎ ` + 6-space hanging indent.
        let nested_line = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("ネストされた項目"))
            })
            .cloned()
            .expect("nested bullet");
        let wrapped_nested = wrap_line(nested_line, 24);
        assert!(
            wrapped_nested.len() >= 2,
            "expected nested wrap: {wrapped_nested:?}"
        );
        for (idx, row) in wrapped_nested.iter().enumerate() {
            assert!(row.width() <= 24, "row {idx} exceeded width: {row:?}");
            assert_eq!(row.spans[0].content.as_ref(), "▎ ", "row {idx}: {row:?}");
            if idx > 0 {
                assert_eq!(
                    row.spans[1].content.as_ref(),
                    "      ",
                    "row {idx}: {row:?}"
                );
            }
        }

        // Ordered list item inside callout: continuation rows keep `▎ ` + 5-space hanging indent (`  1. `).
        let ordered_line = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("番号付きリスト"))
            })
            .cloned()
            .expect("ordered item");
        let wrapped_ordered = wrap_line(ordered_line, 24);
        assert!(
            wrapped_ordered.len() >= 2,
            "expected ordered wrap: {wrapped_ordered:?}"
        );
        for (idx, row) in wrapped_ordered.iter().enumerate() {
            assert!(row.width() <= 24, "row {idx} exceeded width: {row:?}");
            assert_eq!(row.spans[0].content.as_ref(), "▎ ", "row {idx}: {row:?}");
            if idx > 0 {
                assert_eq!(row.spans[1].content.as_ref(), "     ", "row {idx}: {row:?}");
            }
        }

        // Task list item inside callout: continuation rows align past `  • ☐ ` (6 spaces).
        let task_line = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("タスクリスト"))
            })
            .cloned()
            .expect("task item");
        let wrapped_task = wrap_line(task_line, 24);
        assert!(
            wrapped_task.len() >= 2,
            "expected task wrap: {wrapped_task:?}"
        );
        for (idx, row) in wrapped_task.iter().enumerate() {
            assert!(row.width() <= 24, "row {idx} exceeded width: {row:?}");
            assert_eq!(row.spans[0].content.as_ref(), "▎ ", "row {idx}: {row:?}");
            if idx > 0 {
                assert_eq!(
                    row.spans[1].content.as_ref(),
                    "      ",
                    "row {idx}: {row:?}"
                );
            }
        }

        // Very narrow widths never panic or overflow even with wide CJK characters.
        let narrow_source = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("feat(router)"))
            })
            .cloned()
            .expect("callout bullet");
        for width in 2..=10 {
            let wrapped = wrap_line(narrow_source.clone(), width);
            assert!(
                wrapped.iter().all(|row| row.width() <= width),
                "width={width} overflowed: {:?}",
                wrapped.iter().map(Line::width).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn wrap_line_preserves_regular_list_hanging_indent_and_code_block_border() {
        let md = concat!(
            "- 通常の箇条書きでも長いテキストは折り返されます\n",
            "  - ネスト箇条書きの長いテキストも折り返されます\n",
            "1. 番号付きリストの長いテキストも折り返されます\n",
            "- [ ] タスクリストの長いテキストも折り返されます\n",
            "\n",
            "```rust\n",
            "let very_long_identifier_name = compute_something_with_long_name(argument_one);\n",
            "```\n",
        );
        let lines = markdown_to_lines(md, theme::white(), None, None);

        let check_list_indent = |needle: &str, expected_indent: &str| {
            let line = lines
                .iter()
                .find(|line| line.spans.iter().any(|s| s.content.contains(needle)))
                .cloned()
                .unwrap_or_else(|| panic!("missing line for {needle}"));
            let wrapped = wrap_line(line, 24);
            assert!(
                wrapped.len() >= 2,
                "expected wrap for {needle}: {wrapped:?}"
            );
            for (idx, row) in wrapped.iter().enumerate() {
                assert!(row.width() <= 24, "{needle} row {idx} overflowed: {row:?}");
                if idx > 0 {
                    assert_eq!(
                        row.spans[0].content.as_ref(),
                        expected_indent,
                        "{needle} row {idx}: {row:?}"
                    );
                }
            }
        };

        check_list_indent("通常の箇条書き", "    ");
        check_list_indent("ネスト箇条書き", "      ");
        check_list_indent("番号付きリスト", "     ");
        check_list_indent("タスクリスト", "      ");

        let code_line = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|s| s.content.contains("very_long_identifier_name"))
            })
            .cloned()
            .expect("code line");
        let wrapped_code = wrap_line(code_line, 32);
        assert!(
            wrapped_code.len() >= 2,
            "expected code wrap: {wrapped_code:?}"
        );
        for (idx, row) in wrapped_code.iter().enumerate() {
            assert!(row.width() <= 32, "code row {idx} overflowed: {row:?}");
            assert_eq!(
                row.spans[0].content.as_ref(),
                "▎ ",
                "code row {idx}: {row:?}"
            );
            assert_eq!(
                row.spans[0].style.fg,
                Some(theme::code_block_border_fg()),
                "code row {idx}: {row:?}"
            );
        }
    }

    #[test]
    fn plain_blockquote_keeps_continuous_border_single_leading_blank_and_separates_distinct_quotes()
    {
        let md = concat!(
            "Intro paragraph\n",
            "\n",
            "> First quoted paragraph\n",
            ">\n",
            "> - quoted bullet\n",
            ">\n",
            "> Second quoted paragraph\n",
            "\n",
            "> Separate quote\n",
        );
        let lines = markdown_to_lines(md, theme::white(), None, None);
        let intro_idx = lines
            .iter()
            .position(|l| {
                l.spans
                    .iter()
                    .any(|s| s.content.contains("Intro paragraph"))
            })
            .expect("intro");
        let first_q_idx = lines
            .iter()
            .position(|l| {
                l.spans
                    .iter()
                    .any(|s| s.content.contains("First quoted paragraph"))
            })
            .expect("first quote");
        assert_eq!(
            first_q_idx,
            intro_idx + 2,
            "expected a single blank line before plain blockquote: {lines:?}"
        );

        let second_q_idx = lines
            .iter()
            .position(|l| {
                l.spans
                    .iter()
                    .any(|s| s.content.contains("Second quoted paragraph"))
            })
            .expect("second quote");
        for (idx, line) in lines[first_q_idx..=second_q_idx].iter().enumerate() {
            assert_eq!(
                line.spans[0].content.as_ref(),
                "▎ ",
                "internal plain quote row {idx} lost border: {line:?}"
            );
            assert_eq!(
                line.spans[0].style.fg,
                Some(theme::blockquote_border_fg()),
                "internal plain quote row {idx}: {line:?}"
            );
        }

        let separate_idx = lines
            .iter()
            .position(|l| l.spans.iter().any(|s| s.content.contains("Separate quote")))
            .expect("separate quote");
        assert_eq!(separate_idx, second_q_idx + 2);
        assert!(
            lines[second_q_idx + 1]
                .spans
                .iter()
                .all(|s| s.content.is_empty()),
            "expected borderless blank line between separate blockquotes: {:?}",
            lines[second_q_idx + 1]
        );
    }

    #[test]
    fn callout_supports_headings_code_blocks_rules_nested_quotes_strikethrough_and_refs() {
        set_repo_base_url("https://github.com/acme/rocket");
        let important_fg = Color::Rgb(130, 80, 223);
        let md = concat!(
            "> [!IMPORTANT]\n",
            "> ### Subheading\n",
            ">\n",
            "> Check ~~old~~ and #42 and [guide][g]\n",
            ">\n",
            "> ```rust\n",
            "> fn check() {}\n",
            "> ```\n",
            ">\n",
            "> > nested quote\n",
            ">\n",
            "> ---\n",
            ">\n",
            "> After nested\n",
            "\n",
            "[g]: https://example.com/guide\n",
        );
        let lines = markdown_to_lines(md, theme::white(), None, None);
        set_repo_base_url("");

        // Every line in the callout keeps the purple outer border, and trailing ref defs emit no extra lines.
        for (idx, line) in lines.iter().enumerate() {
            assert_eq!(
                line.spans.first().map(|s| s.content.as_ref()),
                Some("▎ "),
                "callout row {idx} lost outer border: {line:?}"
            );
            assert_eq!(
                line.spans[0].style.fg,
                Some(important_fg),
                "callout row {idx}: {line:?}"
            );
        }

        // Heading inside callout keeps heading color + outer border.
        let heading = lines
            .iter()
            .flat_map(|l| &l.spans)
            .find(|s| s.content.contains("Subheading"))
            .expect("subheading");
        assert_eq!(heading.style.fg, Some(theme::cyan()));

        // Strikethrough inside callout gets CROSSED_OUT.
        let strike = lines
            .iter()
            .flat_map(|l| &l.spans)
            .find(|s| s.content.contains("old"))
            .expect("strikethrough");
        assert!(strike.style.add_modifier.contains(Modifier::CROSSED_OUT));

        // Bare issue ref and reference-style link inside callout are styled as links.
        let issue = lines
            .iter()
            .flat_map(|l| &l.spans)
            .find(|s| s.content == "#42")
            .expect("issue ref");
        assert_eq!(issue.style.fg, Some(LINK_FG));
        let ref_link = lines
            .iter()
            .flat_map(|l| &l.spans)
            .find(|s| s.content == "guide")
            .expect("reference link");
        assert_eq!(ref_link.style.fg, Some(LINK_FG));

        // Code block inside callout keeps both outer callout border and inner code border.
        let code_row = lines
            .iter()
            .find(|l| l.spans.iter().any(|s| s.content.contains("fn check")))
            .expect("code row");
        assert_eq!(code_row.spans[0].style.fg, Some(important_fg));
        assert_eq!(code_row.spans[1].content.as_ref(), "▎ ");
        assert_eq!(
            code_row.spans[1].style.fg,
            Some(theme::code_block_border_fg())
        );

        // Nested quote has both outer callout border and inner blockquote border,
        // and text after the nested quote still keeps the outer callout border.
        let nested_row = lines
            .iter()
            .find(|l| l.spans.iter().any(|s| s.content.contains("nested quote")))
            .expect("nested quote row");
        assert_eq!(nested_row.spans[0].style.fg, Some(important_fg));
        assert_eq!(nested_row.spans[1].content.as_ref(), "▎ ");
        assert_eq!(
            nested_row.spans[1].style.fg,
            Some(theme::blockquote_border_fg())
        );

        let after_row = lines
            .iter()
            .find(|l| l.spans.iter().any(|s| s.content.contains("After nested")))
            .expect("after nested row");
        assert_eq!(after_row.spans[0].style.fg, Some(important_fg));
        assert_ne!(after_row.spans[1].content.as_ref(), "▎ ");
    }

    #[test]
    fn list_soft_break_continuation_keeps_hanging_indent_inside_and_outside_callouts() {
        let md = concat!(
            "- first plain line\n",
            "  second plain line that is long enough to wrap\n",
            "\n",
            "> [!IMPORTANT]\n",
            "> - first callout line\n",
            ">   second callout line that is long enough to wrap\n",
        );
        let lines = markdown_to_lines(md, theme::white(), None, None);

        let plain_cont = lines
            .iter()
            .find(|l| l.spans.iter().any(|s| s.content.contains("second plain")))
            .cloned()
            .expect("plain soft break");
        assert_eq!(plain_cont.spans[0].content.as_ref(), "    ");
        let wrapped_plain = wrap_line(plain_cont, 24);
        assert!(wrapped_plain.len() >= 2);
        for row in &wrapped_plain {
            assert_eq!(row.spans[0].content.as_ref(), "    ", "{row:?}");
        }

        let callout_cont = lines
            .iter()
            .find(|l| l.spans.iter().any(|s| s.content.contains("second callout")))
            .cloned()
            .expect("callout soft break");
        assert_eq!(callout_cont.spans[0].content.as_ref(), "▎ ");
        assert_eq!(callout_cont.spans[1].content.as_ref(), "    ");
        let wrapped_callout = wrap_line(callout_cont, 26);
        assert!(wrapped_callout.len() >= 2);
        for row in &wrapped_callout {
            assert_eq!(row.spans[0].content.as_ref(), "▎ ", "{row:?}");
            assert_eq!(row.spans[1].content.as_ref(), "    ", "{row:?}");
        }
    }
}
