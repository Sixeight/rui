pub(super) use crate::markdown::syntax::{boost_fg, dim_color, highlight_content_inner};

use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use syntect::easy::HighlightLines;
use syntect::highlighting::Theme;
use syntect::parsing::{SyntaxReference, SyntaxSet};

use std::cell::RefCell;

use crate::types::DiffLine;

use super::helpers::hunk_header_line_with_badge_and_gap;
use super::render_cache::RenderCache;

mod app;

pub(super) trait SyntaxContext {
    fn syntax_set(&self) -> &SyntaxSet;
    fn theme(&self) -> &Theme;
    fn render_cache(&self) -> &RefCell<RenderCache>;
}

pub type FileHighlights = Vec<Vec<(syntect::highlighting::Style, String)>>;

// Diff line colors (resolved from the active dark/light palette)
#[inline]
pub(super) fn bg_added() -> Color {
    crate::ui::theme::palette().bg_added
}
#[inline]
pub(super) fn bg_removed() -> Color {
    crate::ui::theme::palette().bg_removed
}
#[inline]
pub(super) fn bg_added_emph() -> Color {
    crate::ui::theme::palette().bg_added_emph
}
#[inline]
pub(super) fn bg_removed_emph() -> Color {
    crate::ui::theme::palette().bg_removed_emph
}
#[inline]
pub(super) fn bg_added_solo() -> Color {
    bg_added()
}
#[inline]
pub(super) fn bg_removed_solo() -> Color {
    bg_removed()
}
#[inline]
pub(super) fn bg_gutter_added() -> Color {
    crate::ui::theme::palette().bg_gutter_added
}
#[inline]
pub(super) fn bg_gutter_removed() -> Color {
    crate::ui::theme::palette().bg_gutter_removed
}
#[inline]
pub(super) fn bg_context() -> Color {
    crate::ui::theme::palette().bg_context
}
#[inline]
pub(super) fn bg_empty() -> Color {
    crate::ui::theme::surface_subtle()
}
#[inline]
pub(super) fn fg_line_number() -> Color {
    crate::ui::theme::palette().fg_line_number
}
#[inline]
pub(super) fn fg_panel_separator() -> Color {
    crate::ui::theme::border()
}
#[inline]
pub(super) fn cursor_bg() -> Color {
    crate::ui::theme::cursor_bg()
}
#[inline]
pub(super) fn bg_range_selection() -> Color {
    crate::ui::theme::palette().bg_range_selection
}
#[inline]
pub(super) fn fg_ln_cursor() -> Color {
    crate::ui::theme::white()
}
#[inline]
pub(super) fn fg_markdown_body() -> Color {
    crate::ui::theme::white()
}
#[inline]
pub(super) fn fg_comment_header() -> Color {
    crate::ui::theme::yellow()
}
#[inline]
pub(super) fn fg_comment_body() -> Color {
    crate::ui::theme::white()
}
#[inline]
pub(super) fn fg_comment_bar() -> Color {
    crate::ui::theme::palette().fg_comment_bar
}
#[inline]
pub(super) fn fg_comment_border() -> Color {
    crate::ui::theme::border()
}
#[inline]
pub(super) fn bg_comment_card() -> Color {
    crate::ui::theme::surface_subtle()
}
#[inline]
pub(super) fn bg_card_header() -> Color {
    crate::ui::theme::surface_card()
}
/// Elevated strip behind the current file path in the diff panel.
#[inline]
pub(super) fn bg_diff_file_header() -> Color {
    crate::ui::theme::surface_header()
}
#[inline]
pub(super) fn fg_diff_file_path() -> Color {
    crate::ui::theme::white()
}
#[inline]
pub(super) fn bg_pending() -> Color {
    crate::ui::theme::palette().bg_pending
}
#[inline]
pub(super) fn fg_pending_header() -> Color {
    crate::ui::theme::yellow()
}
#[inline]
pub(super) fn fg_pending_body() -> Color {
    crate::ui::theme::palette().fg_pending_body
}
#[inline]
pub(super) fn fg_pending_bar() -> Color {
    crate::ui::theme::palette().fg_pending_bar
}
#[inline]
pub(super) fn fg_pending_border() -> Color {
    crate::ui::theme::palette().fg_pending_border
}
#[inline]
pub(super) fn bg_hunk_header() -> Color {
    crate::ui::theme::palette().bg_hunk_header
}
#[inline]
pub(super) fn fg_hunk_func() -> Color {
    crate::ui::theme::palette().fg_hunk_func
}
#[inline]
pub(super) fn fg_hunk_sep() -> Color {
    crate::ui::theme::separator_color()
}
#[inline]
pub(super) fn fg_gutter_added() -> Color {
    crate::ui::theme::green()
}
#[inline]
pub(super) fn fg_gutter_removed() -> Color {
    crate::ui::theme::red()
}
#[inline]
pub(super) fn bg_moved_added() -> Color {
    crate::ui::theme::palette().bg_moved_added
}
#[inline]
pub(super) fn bg_moved_removed() -> Color {
    crate::ui::theme::palette().bg_moved_removed
}
#[inline]
pub(super) fn bg_changed_since_refresh() -> Color {
    crate::ui::theme::palette().bg_changed_since_refresh
}
#[inline]
pub(super) fn bg_gutter_moved_added() -> Color {
    crate::ui::theme::palette().bg_gutter_moved_added
}
#[inline]
pub(super) fn bg_gutter_moved_removed() -> Color {
    crate::ui::theme::palette().bg_gutter_moved_removed
}
#[inline]
pub(super) fn fg_code_quote_bar() -> Color {
    crate::ui::theme::blue()
}
#[inline]
pub(super) fn fg_line_length_marker() -> Color {
    crate::ui::theme::palette().fg_line_length_marker
}
#[inline]
pub(super) fn fg_gutter_added_critical() -> Color {
    crate::ui::theme::palette().fg_gutter_added_critical
}
#[inline]
pub(super) fn fg_gutter_removed_critical() -> Color {
    crate::ui::theme::palette().fg_gutter_removed_critical
}
#[inline]
pub(super) fn bg_gutter_added_critical() -> Color {
    crate::ui::theme::palette().bg_gutter_added_critical
}
#[inline]
pub(super) fn bg_gutter_removed_critical() -> Color {
    crate::ui::theme::palette().bg_gutter_removed_critical
}
#[inline]
pub(super) fn fg_hidden_comment() -> Color {
    crate::ui::theme::blue()
}
#[inline]
pub(super) fn bg_hidden_comment() -> Color {
    crate::ui::theme::palette().bg_hidden_comment
}
/// Fold placeholder foreground.
#[inline]
pub(super) fn fg_fold() -> Color {
    crate::ui::theme::palette().fg_fold
}
/// Fold placeholder background.
#[inline]
pub(super) fn bg_fold() -> Color {
    crate::ui::theme::palette().bg_fold
}
pub(super) fn gutter_char_for_importance(
    importance: crate::pipeline::types::LineImportance,
) -> &'static str {
    use crate::pipeline::types::LineImportance;
    match importance {
        LineImportance::Trivial => " ",
        LineImportance::Low | LineImportance::Medium => "▎",
        LineImportance::High => "▌",
        LineImportance::Critical => "█",
    }
}
pub(super) fn bg_variant(bg: Option<Color>, dim: bool) -> u8 {
    let base = match bg {
        None => 0,
        Some(Color::Rgb(r, g, b)) => ((r as u16 ^ g as u16 ^ b as u16) & 0x7f) as u8 + 1,
        Some(_) => 0x80,
    };
    if dim { base | 0x80 } else { base }
}

pub(super) fn highlight_content(
    content: &str,
    syntax: &SyntaxReference,
    context: &dyn SyntaxContext,
    bg: Option<Color>,
) -> Vec<Span<'static>> {
    cached_highlight(content, syntax, context, bg, false)
}

pub(super) fn highlight_context(
    content: &str,
    syntax: &SyntaxReference,
    context: &dyn SyntaxContext,
) -> Vec<Span<'static>> {
    cached_highlight(content, syntax, context, None, false)
}

pub(super) fn cached_highlight(
    content: &str,
    syntax: &SyntaxReference,
    context: &dyn SyntaxContext,
    bg: Option<Color>,
    dim: bool,
) -> Vec<Span<'static>> {
    let key = (crate::hash_str(content), bg_variant(bg, dim));
    {
        let rc = context.render_cache();
        let cache = rc.borrow();
        if let Some(cached) = cache.syntax().get(&key) {
            return cached.clone();
        }
    }
    let result = highlight_content_inner(
        content,
        syntax,
        context.syntax_set(),
        context.theme(),
        bg,
        dim,
    );
    {
        let rc = context.render_cache();
        let mut cache = rc.borrow_mut();
        cache.syntax_mut().insert(key, result.clone());
    }
    result
}

#[cfg(test)]
pub(super) fn precompute_file_highlights(
    annotated: &crate::pipeline::types::AnnotatedDiff,
    syntax: &SyntaxReference,
    ss: &SyntaxSet,
    theme: &Theme,
) -> Vec<Vec<(syntect::highlighting::Style, String)>> {
    precompute_file_highlights_with_source(annotated, syntax, ss, theme, None)
}

const MAX_SOURCE_LINES_FOR_SYNTAX_WARMUP: usize = 20_000;

pub(super) fn precompute_file_highlights_with_source(
    annotated: &crate::pipeline::types::AnnotatedDiff,
    syntax: &SyntaxReference,
    ss: &SyntaxSet,
    theme: &Theme,
    source: Option<&str>,
) -> Vec<Vec<(syntect::highlighting::Style, String)>> {
    use crate::pipeline::types::AnnotatedLineKind;
    let lines = &annotated.lines;
    // Track the last Removed line index within each hunk so Context lines after
    // it (and entire add-only hunks / new files) skip redundant `hl_old` work.
    let mut last_removed_in_hunk = vec![None; lines.len()];
    let mut last_rem: Option<usize> = None;
    for idx in (0..lines.len()).rev() {
        match lines[idx].kind {
            AnnotatedLineKind::HunkHeader => {
                last_rem = None;
            }
            AnnotatedLineKind::Removed => {
                last_rem = Some(idx);
                last_removed_in_hunk[idx] = last_rem;
            }
            _ => {
                last_removed_in_hunk[idx] = last_rem;
            }
        }
    }

    let source_lines: Option<Vec<&str>> = source
        .map(|s| s.lines().collect::<Vec<_>>())
        .filter(|v| v.len() <= MAX_SOURCE_LINES_FOR_SYNTAX_WARMUP);
    let mut warmed_new = 0usize;
    let mut warmed_old = 0usize;

    fn warm_highlighter<'a>(
        hl: &mut HighlightLines<'a>,
        warmed: &mut usize,
        target: usize,
        src: &[&str],
        syntax: &SyntaxReference,
        theme: &'a Theme,
        ss: &SyntaxSet,
    ) {
        if target < *warmed {
            *hl = HighlightLines::new(syntax, theme);
            *warmed = 0;
        }
        let end = target.min(src.len());
        for line in &src[*warmed..end] {
            let _ = hl.highlight_line(line, ss);
        }
        *warmed = end;
    }

    let mut hl_old = HighlightLines::new(syntax, theme);
    let mut hl_new = HighlightLines::new(syntax, theme);
    let mut result = Vec::with_capacity(lines.len());

    for (idx, aline) in lines.iter().enumerate() {
        match aline.kind {
            AnnotatedLineKind::HunkHeader => {
                if let Some(ref src) = source_lines
                    && let Some((_, new_start)) = crate::types::parse_hunk_header(&aline.content)
                    && new_start >= 1
                {
                    let target = (new_start as usize).saturating_sub(1);
                    warm_highlighter(&mut hl_new, &mut warmed_new, target, src, syntax, theme, ss);
                    let hunk_has_removed = lines.get(idx + 1).is_some()
                        && last_removed_in_hunk
                            .get(idx + 1)
                            .copied()
                            .flatten()
                            .is_some();
                    if hunk_has_removed {
                        warm_highlighter(
                            &mut hl_old,
                            &mut warmed_old,
                            target,
                            src,
                            syntax,
                            theme,
                            ss,
                        );
                    } else {
                        hl_old = HighlightLines::new(syntax, theme);
                        warmed_old = 0;
                    }
                } else {
                    hl_old = HighlightLines::new(syntax, theme);
                    hl_new = HighlightLines::new(syntax, theme);
                    warmed_old = 0;
                    warmed_new = 0;
                }
                result.push(Vec::new());
            }
            AnnotatedLineKind::Context => {
                if last_removed_in_hunk[idx].is_some() {
                    let _ = hl_old.highlight_line(&aline.content, ss);
                    if source_lines.is_some() {
                        warmed_old += 1;
                    }
                }
                let spans = hl_new
                    .highlight_line(&aline.content, ss)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(s, t)| (s, t.to_string()))
                    .collect();
                if source_lines.is_some() {
                    warmed_new += 1;
                }
                result.push(spans);
            }
            AnnotatedLineKind::Added => {
                let spans = hl_new
                    .highlight_line(&aline.content, ss)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(s, t)| (s, t.to_string()))
                    .collect();
                if source_lines.is_some() {
                    warmed_new += 1;
                }
                result.push(spans);
            }
            AnnotatedLineKind::Removed => {
                let spans = hl_old
                    .highlight_line(&aline.content, ss)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(s, t)| (s, t.to_string()))
                    .collect();
                if source_lines.is_some() {
                    warmed_old += 1;
                }
                result.push(spans);
            }
            AnnotatedLineKind::Header => {
                result.push(Vec::new());
            }
        }
    }

    result
}

pub(super) fn spans_from_precomputed(
    precomputed: &[(syntect::highlighting::Style, String)],
    bg: Option<Color>,
    dim: bool,
) -> Vec<Span<'static>> {
    precomputed
        .iter()
        .map(|(style, text)| {
            let (r, g, b) = if dim {
                dim_color(style.foreground.r, style.foreground.g, style.foreground.b)
            } else if bg.is_some() {
                boost_fg(style.foreground.r, style.foreground.g, style.foreground.b)
            } else {
                (style.foreground.r, style.foreground.g, style.foreground.b)
            };
            let fg = Color::Rgb(r, g, b);
            let mut s = Style::default().fg(fg);
            if let Some(bg) = bg {
                s = s.bg(bg);
            }
            Span::styled(text.to_string(), s)
        })
        .collect()
}

fn visualize_whitespace_spans(mut spans: Vec<Span<'static>>) -> Vec<Span<'static>> {
    // Count trailing spaces across all spans
    let mut trailing = 0usize;
    for span in spans.iter().rev() {
        let s = span.content.as_ref();
        let trimmed_len = s.trim_end_matches(' ').len();
        trailing += s.len() - trimmed_len;
        if trimmed_len > 0 {
            break;
        }
    }
    if trailing == 0 {
        return spans;
    }
    let mut remaining = trailing;
    for span in spans.iter_mut().rev() {
        let s = span.content.to_string();
        let trimmed_len = s.trim_end_matches(' ').len();
        let span_trailing = s.len() - trimmed_len;
        let replace_count = span_trailing.min(remaining);
        if replace_count > 0 {
            let prefix = &s[..s.len() - replace_count];
            let new_text: String = prefix
                .chars()
                .chain(std::iter::repeat_n('·', replace_count))
                .collect();
            *span = Span::styled(new_text, span.style);
            remaining -= replace_count;
        }
        if remaining == 0 {
            break;
        }
    }
    spans
}

pub(super) fn find_syntax<'a>(path: &str, ss: &'a SyntaxSet) -> &'a SyntaxReference {
    crate::markdown::syntax::find_syntax(path, ss)
}

pub(super) fn highlight_code_snippet_lines(
    path: &str,
    snippet_lines: &[String],
    start_line: u64,
    end_line: Option<u64>,
    ss: &SyntaxSet,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let clean_path = path.split('?').next().unwrap_or(path);
    let syntax = find_syntax(clean_path, ss);
    let is_plain_text = syntax.name == ss.find_syntax_plain_text().name;
    let mut highlighter = (!is_plain_text).then(|| HighlightLines::new(syntax, theme));
    let start = start_line as usize;
    let end = end_line
        .map_or(start, |end| end as usize)
        .max(start + snippet_lines.len().saturating_sub(1));
    let line_no_width = end.to_string().len();
    let border_style = Style::default().fg(crate::ui::theme::code_block_border_fg());
    let line_no_style = Style::default().fg(fg_line_number());
    let code_style = Style::default().fg(crate::ui::theme::code_block_fg());

    snippet_lines
        .iter()
        .enumerate()
        .map(|(index, content)| {
            let mut spans = vec![
                Span::styled("│ ", border_style),
                Span::styled(
                    format!("{:>width$}", start + index, width = line_no_width),
                    line_no_style,
                ),
                Span::styled(" │ ", border_style),
            ];
            if let Some(hl) = highlighter.as_mut()
                && let Ok(ranges) = hl.highlight_line(content, ss)
            {
                spans.extend(ranges.into_iter().map(|(style, text)| {
                    Span::styled(
                        text.to_string(),
                        Style::default().fg(Color::Rgb(
                            style.foreground.r,
                            style.foreground.g,
                            style.foreground.b,
                        )),
                    )
                }));
            } else {
                spans.push(Span::styled(content.clone(), code_style));
            }
            Line::from(spans)
        })
        .collect()
}

pub(super) fn brighten_color(color: Color) -> Color {
    match color {
        Color::Rgb(r, g, b) if crate::ui::theme::is_light() => Color::Rgb(
            r.saturating_sub(18),
            g.saturating_sub(18),
            b.saturating_sub(18),
        ),
        Color::Rgb(r, g, b) => Color::Rgb(
            r.saturating_add(30),
            g.saturating_add(30),
            b.saturating_add(30),
        ),
        _ => cursor_bg(),
    }
}

pub(super) fn review_border(focused: bool) -> Style {
    crate::ui::theme::panel_border(focused)
}

// diff_title_style kept for callers that want the shared path emphasis style
#[allow(dead_code)]
pub(super) fn diff_title_style() -> Style {
    Style::default()
        .fg(fg_diff_file_path())
        .add_modifier(ratatui::style::Modifier::BOLD)
}

pub(super) use rui_core::pipeline::word_diff::compute_emphasis_ranges;

pub(super) fn apply_emphasis(
    spans: Vec<Span<'static>>,
    emph_ranges: &[(usize, usize)],
    emph_bg: Color,
    emph_fg: Option<Color>,
) -> Vec<Span<'static>> {
    if emph_ranges.is_empty() {
        return spans;
    }
    let mut result = Vec::new();
    let mut byte_pos = 0;
    let mut ri = 0;
    for span in spans {
        let text = span.content.to_string();
        let span_end = byte_pos + text.len();
        let base_style = span.style;
        let mut cur = byte_pos;
        while cur < span_end {
            while ri < emph_ranges.len() && emph_ranges[ri].1 <= cur {
                ri += 1;
            }
            if ri < emph_ranges.len() && emph_ranges[ri].0 <= cur {
                let seg_end = emph_ranges[ri].1.min(span_end);
                let slice =
                    super::helpers::slice_on_boundary(&text, cur - byte_pos, seg_end - byte_pos);
                if !slice.is_empty() {
                    result.push(Span::styled(
                        slice.to_string(),
                        if let Some(fg) = emph_fg {
                            base_style.bg(emph_bg).fg(fg)
                        } else {
                            base_style.bg(emph_bg)
                        },
                    ));
                }
                cur = seg_end;
            } else {
                let seg_end = if ri < emph_ranges.len() {
                    emph_ranges[ri].0.min(span_end)
                } else {
                    span_end
                };
                let slice =
                    super::helpers::slice_on_boundary(&text, cur - byte_pos, seg_end - byte_pos);
                if !slice.is_empty() {
                    result.push(Span::styled(slice.to_string(), base_style));
                }
                cur = seg_end;
            }
        }
        byte_pos = span_end;
    }
    result
}

pub(super) fn highlight_with_word_diff(
    content: &str,
    paired: &str,
    is_added: bool,
    syntax: &SyntaxReference,
    context: &dyn SyntaxContext,
    precomputed: Option<&[(syntect::highlighting::Style, String)]>,
) -> Vec<Span<'static>> {
    let solo_bg = if is_added {
        bg_added_solo()
    } else {
        bg_removed_solo()
    };
    let base_bg = if is_added { bg_added() } else { bg_removed() };
    let emph_bg = if is_added {
        bg_added_emph()
    } else {
        bg_removed_emph()
    };
    let cache_key = (crate::hash_str(content), crate::hash_str(paired), is_added);
    let emph = {
        let rc = context.render_cache();
        let cache = rc.borrow();
        cache.word_diff().get(&cache_key).cloned()
    };
    let emph = emph.unwrap_or_else(|| {
        let computed = compute_emphasis_ranges(content, paired, is_added);
        let rc = context.render_cache();
        let mut cache = rc.borrow_mut();
        cache.word_diff_mut().insert(cache_key, computed.clone());
        computed
    });
    if should_use_solo_word_diff_bg(content, &emph) {
        return if let Some(pre) = precomputed {
            spans_from_precomputed(pre, Some(solo_bg), false)
        } else {
            highlight_content(content, syntax, context, Some(solo_bg))
        };
    }
    let base = if let Some(pre) = precomputed {
        spans_from_precomputed(pre, Some(base_bg), false)
    } else {
        highlight_content(content, syntax, context, Some(base_bg))
    };
    apply_emphasis(base, &emph, emph_bg, None)
}

fn should_use_solo_word_diff_bg(content: &str, emph_ranges: &[(usize, usize)]) -> bool {
    let emph_bytes: usize = emph_ranges.iter().map(|(s, e)| e - s).sum();
    let trimmed_len = content.trim().len().max(1);
    emph_bytes > trimmed_len * 9 / 10
}

/// Replace trailing spaces with `·` for whitespace visualization.
pub(super) fn visualize_whitespace(content: &str) -> String {
    let trimmed_end = content.trim_end_matches(' ');
    let trailing_count = content.len() - trimmed_end.len();
    if trailing_count == 0 {
        return content.to_string();
    }
    let mut result = String::with_capacity(content.len());
    result.push_str(trimmed_end);
    for _ in 0..trailing_count {
        result.push('·');
    }
    result
}

pub(super) fn append_line_length_marker(
    mut line: Line<'static>,
    content: &str,
    limit: usize,
) -> Line<'static> {
    if super::helpers::display_width(content) > limit {
        line.spans.push(Span::styled(
            "»",
            Style::default().fg(fg_line_length_marker()),
        ));
    }
    line
}

#[allow(clippy::too_many_arguments)]
pub(super) fn diff_line_to_line(
    line: &DiffLine,
    paired: Option<&str>,
    syntax: &SyntaxReference,
    context: &dyn SyntaxContext,
    is_moved: bool,
    is_low_importance: bool,
    is_reformat_significant: bool,
    precomputed: Option<&[(syntect::highlighting::Style, String)]>,
    show_whitespace: bool,
) -> Line<'static> {
    let maybe_ws = |spans: Vec<Span<'static>>| -> Vec<Span<'static>> {
        if show_whitespace && precomputed.is_some() {
            visualize_whitespace_spans(spans)
        } else {
            spans
        }
    };
    match line {
        DiffLine::Added(content) => {
            let solo_bg = if is_reformat_significant {
                bg_added_emph()
            } else if is_moved {
                bg_moved_added()
            } else {
                bg_added_solo()
            };
            let spans = if is_low_importance {
                if let Some(pre) = precomputed {
                    spans_from_precomputed(pre, Some(solo_bg), true)
                } else {
                    cached_highlight(content, syntax, context, Some(solo_bg), true)
                }
            } else if !is_moved
                && !is_reformat_significant
                && let Some(paired) = paired
            {
                highlight_with_word_diff(content, paired, true, syntax, context, precomputed)
            } else if let Some(pre) = precomputed {
                spans_from_precomputed(pre, Some(solo_bg), false)
            } else {
                highlight_content(content, syntax, context, Some(solo_bg))
            };
            Line::from(maybe_ws(spans))
        }
        DiffLine::Removed(content) => {
            let solo_bg = if is_reformat_significant {
                bg_removed_emph()
            } else if is_moved {
                bg_moved_removed()
            } else {
                bg_removed_solo()
            };
            let spans = if is_low_importance {
                if let Some(pre) = precomputed {
                    spans_from_precomputed(pre, Some(solo_bg), true)
                } else {
                    cached_highlight(content, syntax, context, Some(solo_bg), true)
                }
            } else if !is_moved
                && !is_reformat_significant
                && let Some(paired) = paired
            {
                highlight_with_word_diff(content, paired, false, syntax, context, precomputed)
            } else if let Some(pre) = precomputed {
                spans_from_precomputed(pre, Some(solo_bg), false)
            } else {
                highlight_content(content, syntax, context, Some(solo_bg))
            };
            Line::from(maybe_ws(spans))
        }
        DiffLine::Context(content) => {
            let spans = if let Some(pre) = precomputed {
                spans_from_precomputed(pre, None, true)
            } else {
                cached_highlight(content, syntax, context, None, true)
            };
            Line::from(maybe_ws(spans))
        }
        DiffLine::Header(content) => Line::from(Span::styled(
            content.to_string(),
            Style::default().fg(crate::ui::theme::dark_gray()),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn side_cell_to_line(
    cell: &super::side_by_side::SideCell,
    syntax: &SyntaxReference,
    context: &dyn SyntaxContext,
    panel_w: u16,
    is_moved: bool,
    is_low_importance: bool,
    is_reformat_significant: bool,
    precomputed: Option<&[(syntect::highlighting::Style, String)]>,
    show_whitespace: bool,
) -> Line<'static> {
    use super::side_by_side::SideCell;
    let maybe_ws = |spans: Vec<Span<'static>>| -> Vec<Span<'static>> {
        if show_whitespace && precomputed.is_some() {
            visualize_whitespace_spans(spans)
        } else {
            spans
        }
    };
    match cell {
        SideCell::Empty => {
            let fill: String = " ".repeat(panel_w as usize);
            Line::from(Span::styled(fill, Style::default().bg(bg_empty())))
        }
        SideCell::Context(s) => {
            let spans = if let Some(pre) = precomputed {
                spans_from_precomputed(pre, None, true)
            } else {
                cached_highlight(s, syntax, context, None, true)
            };
            Line::from(maybe_ws(spans))
        }
        SideCell::ExpandedContext(s) => {
            let expanded_bg = crate::ui::theme::expanded_context_bg();
            let spans = if let Some(pre) = precomputed {
                spans_from_precomputed(pre, Some(expanded_bg), true)
            } else {
                cached_highlight(s, syntax, context, Some(expanded_bg), true)
            };
            Line::from(maybe_ws(spans))
        }
        SideCell::Removed(s, paired) => {
            let solo_bg = if is_reformat_significant {
                bg_removed_emph()
            } else if is_moved {
                bg_moved_removed()
            } else {
                bg_removed_solo()
            };
            let spans = if is_low_importance {
                if let Some(pre) = precomputed {
                    spans_from_precomputed(pre, Some(solo_bg), true)
                } else {
                    cached_highlight(s, syntax, context, Some(solo_bg), true)
                }
            } else if !is_moved
                && !is_reformat_significant
                && let Some(paired) = paired
            {
                let content =
                    precomputed.map(|pre| pre.iter().map(|(_, t)| t.as_str()).collect::<String>());
                let c = content.as_deref().unwrap_or(s.as_str());
                highlight_with_word_diff(c, paired, false, syntax, context, precomputed)
            } else if let Some(pre) = precomputed {
                spans_from_precomputed(pre, Some(solo_bg), false)
            } else {
                highlight_content(s, syntax, context, Some(solo_bg))
            };
            Line::from(maybe_ws(spans))
        }
        SideCell::Added(s, paired) => {
            let solo_bg = if is_reformat_significant {
                bg_added_emph()
            } else if is_moved {
                bg_moved_added()
            } else {
                bg_added_solo()
            };
            let spans = if is_low_importance {
                if let Some(pre) = precomputed {
                    spans_from_precomputed(pre, Some(solo_bg), true)
                } else {
                    cached_highlight(s, syntax, context, Some(solo_bg), true)
                }
            } else if !is_moved
                && !is_reformat_significant
                && let Some(paired) = paired
            {
                let content =
                    precomputed.map(|pre| pre.iter().map(|(_, t)| t.as_str()).collect::<String>());
                let c = content.as_deref().unwrap_or(s.as_str());
                highlight_with_word_diff(c, paired, true, syntax, context, precomputed)
            } else if let Some(pre) = precomputed {
                spans_from_precomputed(pre, Some(solo_bg), false)
            } else {
                highlight_content(s, syntax, context, Some(solo_bg))
            };
            Line::from(maybe_ws(spans))
        }
        SideCell::Header(s) => Line::from(Span::styled(
            s.to_string(),
            Style::default().fg(crate::ui::theme::dark_gray()),
        )),
        SideCell::Fold(s) => {
            Line::from(Span::styled(s.to_string(), Style::default().fg(fg_fold())))
        }
        SideCell::HunkHeader(s, bc, badge, gap) => {
            hunk_header_line_with_badge_and_gap(s, panel_w, bc.as_deref(), *badge, *gap)
        }
        SideCell::CommentLine(line, _) => line.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_highlighting_uses_an_independent_context() {
        struct Context<'a> {
            syntax_set: &'a SyntaxSet,
            theme: &'a Theme,
            cache: &'a RefCell<RenderCache>,
        }

        impl SyntaxContext for Context<'_> {
            fn syntax_set(&self) -> &SyntaxSet {
                self.syntax_set
            }

            fn theme(&self) -> &Theme {
                self.theme
            }

            fn render_cache(&self) -> &RefCell<RenderCache> {
                self.cache
            }
        }

        let syntax_set = SyntaxSet::load_defaults_newlines();
        let theme = Theme::default();
        let cache = RefCell::new(RenderCache::new());
        cache.borrow_mut().set_current(0, 0, 0);
        let context = Context {
            syntax_set: &syntax_set,
            theme: &theme,
            cache: &cache,
        };
        let syntax = find_syntax("file.rs", &syntax_set);

        let first = highlight_content("fn main() {}", syntax, &context, None);
        let second = highlight_content("fn main() {}", syntax, &context, None);

        assert_eq!(first, second);
        assert!(!cache.borrow().syntax().is_empty());
    }

    #[test]
    fn review_border_uses_accent_color_for_focus() {
        assert_eq!(
            review_border(true).fg,
            Some(crate::ui::theme::border_focused())
        );
        assert_eq!(review_border(false).fg, Some(fg_panel_separator()));
    }

    #[test]
    fn fold_side_cell_uses_fold_foreground() {
        use super::super::side_by_side::SideCell;
        let app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let syntax = find_syntax("file.rs", app.syntax_set());
        let line = side_cell_to_line(
            &SideCell::Fold(" ⋯ 5 quiet lines ⋯".into()),
            syntax,
            &app,
            80,
            false,
            false,
            false,
            None,
            false,
        );
        assert_eq!(line.spans.len(), 1);
        assert_eq!(line.spans[0].style.fg, Some(fg_fold()));
    }

    #[test]
    fn diff_title_uses_readable_foreground() {
        assert_eq!(diff_title_style().fg, Some(fg_diff_file_path()));
        assert!(
            diff_title_style()
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
    }

    #[test]
    fn visualize_whitespace_trailing_spaces() {
        assert_eq!(visualize_whitespace("hello   "), "hello···");
    }

    #[test]
    fn visualize_whitespace_no_trailing() {
        assert_eq!(visualize_whitespace("hello"), "hello");
    }

    #[test]
    fn visualize_whitespace_only_spaces() {
        assert_eq!(visualize_whitespace("   "), "···");
    }

    #[test]
    fn visualize_whitespace_empty() {
        assert_eq!(visualize_whitespace(""), "");
    }

    #[test]
    fn visualize_whitespace_preserves_leading() {
        assert_eq!(visualize_whitespace("  hello  "), "  hello··");
    }

    #[test]
    fn line_length_marker_short_line() {
        let line = Line::from(vec![Span::raw("short")]);
        let result = append_line_length_marker(line, "short", 120);
        assert_eq!(result.spans.len(), 1);
    }

    #[test]
    fn line_length_marker_long_line() {
        let content = "x".repeat(121);
        let line = Line::from(vec![Span::raw(content.clone())]);
        let result = append_line_length_marker(line, &content, 120);
        assert_eq!(result.spans.len(), 2);
        assert_eq!(result.spans[1].content.as_ref(), "»");
    }

    #[test]
    fn line_length_marker_exact_limit() {
        let content = "x".repeat(120);
        let line = Line::from(vec![Span::raw(content.clone())]);
        let result = append_line_length_marker(line, &content, 120);
        assert_eq!(result.spans.len(), 1);
    }

    #[test]
    fn removed_solo_background_matches_standard_removed_background() {
        assert_eq!(bg_removed_solo(), bg_removed());
    }

    #[test]
    fn gutter_char_marks_all_changes_except_trivial() {
        use crate::pipeline::types::LineImportance;
        assert_eq!(gutter_char_for_importance(LineImportance::Critical), "█");
        assert_eq!(gutter_char_for_importance(LineImportance::High), "▌");
        assert_eq!(gutter_char_for_importance(LineImportance::Medium), "▎");
        assert_eq!(gutter_char_for_importance(LineImportance::Low), "▎");
        assert_eq!(gutter_char_for_importance(LineImportance::Trivial), " ");
    }

    #[test]
    fn precompute_maintains_state_across_lines() {
        use crate::pipeline::types::{
            AnnotatedDiff, AnnotatedLine, AnnotatedLineKind, LineImportance, PairedBlock,
        };
        let ss = crate::app::syntax_set();
        let theme = crate::app::default_theme();
        let syntax = ss
            .find_syntax_by_extension("graphql")
            .or_else(|| ss.find_syntax_by_extension("gql"))
            .unwrap_or_else(|| ss.find_syntax_plain_text());

        let annotated = AnnotatedDiff {
            lines: vec![
                AnnotatedLine {
                    diff_idx: 0,
                    old_line: None,
                    new_line: None,
                    kind: AnnotatedLineKind::HunkHeader,
                    content: "@@ -1,0 +1,4 @@".to_string(),
                    paired_content: None,
                    is_moved: false,
                    ci_annotations: vec![],
                    importance: LineImportance::High,
                    is_indent_only: false,
                    is_adaptive_hidden: false,
                    is_reformat_significant: false,
                    is_substitution: false,
                },
                AnnotatedLine {
                    diff_idx: 1,
                    old_line: None,
                    new_line: Some(1),
                    kind: AnnotatedLineKind::Added,
                    content: "type Query {".to_string(),
                    paired_content: None,
                    is_moved: false,
                    ci_annotations: vec![],
                    importance: LineImportance::High,
                    is_indent_only: false,
                    is_adaptive_hidden: false,
                    is_reformat_significant: false,
                    is_substitution: false,
                },
                AnnotatedLine {
                    diff_idx: 2,
                    old_line: None,
                    new_line: Some(2),
                    kind: AnnotatedLineKind::Added,
                    content: "  users: [User!]!".to_string(),
                    paired_content: None,
                    is_moved: false,
                    ci_annotations: vec![],
                    importance: LineImportance::High,
                    is_indent_only: false,
                    is_adaptive_hidden: false,
                    is_reformat_significant: false,
                    is_substitution: false,
                },
                AnnotatedLine {
                    diff_idx: 3,
                    old_line: None,
                    new_line: Some(3),
                    kind: AnnotatedLineKind::Added,
                    content: "}".to_string(),
                    paired_content: None,
                    is_moved: false,
                    ci_annotations: vec![],
                    importance: LineImportance::High,
                    is_indent_only: false,
                    is_adaptive_hidden: false,
                    is_reformat_significant: false,
                    is_substitution: false,
                },
            ],
            paired_blocks: vec![PairedBlock {
                start: 1,
                removed_count: 0,
                added_count: 3,
                aligned_rows: Vec::new(),
            }],
            comment_map: Default::default(),
            pending_map: Default::default(),
            substitutions: vec![],
        };

        let result = precompute_file_highlights(&annotated, syntax, ss, &theme);
        assert_eq!(result.len(), 4);
        // Hunk header → empty
        assert!(result[0].is_empty());
        // Field line "  users: [User!]!" should have multiple tokens (not just one default span)
        assert!(
            result[2].len() > 1,
            "field line should be tokenized into multiple spans, got {}",
            result[2].len()
        );
    }

    #[test]
    fn spans_from_precomputed_applies_boost_fg() {
        let style = syntect::highlighting::Style {
            foreground: syntect::highlighting::Color {
                r: 50,
                g: 50,
                b: 50,
                a: 255,
            },
            background: syntect::highlighting::Color {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            font_style: syntect::highlighting::FontStyle::empty(),
        };
        let pre = vec![(style, "test".to_string())];
        let spans = spans_from_precomputed(&pre, Some(Color::Rgb(10, 10, 10)), false);
        assert_eq!(spans.len(), 1);
        // With bg=Some, boost_fg should brighten the dark color
        if let Color::Rgb(r, g, b) = spans[0].style.fg.unwrap() {
            assert!(r > 50 && g > 50 && b > 50, "fg should be boosted");
        }
    }

    #[test]
    fn spans_from_precomputed_applies_dim() {
        let style = syntect::highlighting::Style {
            foreground: syntect::highlighting::Color {
                r: 200,
                g: 200,
                b: 200,
                a: 255,
            },
            background: syntect::highlighting::Color {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            font_style: syntect::highlighting::FontStyle::empty(),
        };
        let pre = vec![(style, "test".to_string())];
        let spans = spans_from_precomputed(&pre, Some(Color::Rgb(10, 10, 10)), true);
        assert_eq!(spans.len(), 1);
        if let Color::Rgb(r, _g, _b) = spans[0].style.fg.unwrap() {
            assert!(r < 200, "fg should be dimmed, got r={r}");
        }
    }

    #[test]
    fn visualize_whitespace_spans_replaces_trailing() {
        let spans = vec![Span::raw("hello".to_string()), Span::raw("   ".to_string())];
        let result = visualize_whitespace_spans(spans);
        let text: String = result.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "hello···");
    }

    #[test]
    fn visualize_whitespace_spans_no_trailing() {
        let spans = vec![Span::raw("hello".to_string())];
        let result = visualize_whitespace_spans(spans.clone());
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].content.as_ref(), "hello");
    }

    #[test]
    fn nearly_full_line_insertions_use_solo_bg() {
        let emph = compute_emphasis_ranges("if (!isChecked) {", "}", true);

        assert!(should_use_solo_word_diff_bg("if (!isChecked) {", &emph));
    }

    #[test]
    fn solo_added_background_matches_base_added_background() {
        assert_eq!(bg_added_solo(), bg_added());
        assert_ne!(bg_added_solo(), bg_added_emph());
    }

    #[test]
    fn brighten_color_darkens_surface_in_light_mode() {
        assert_eq!(
            brighten_color(Color::Rgb(40, 50, 60)),
            Color::Rgb(70, 80, 90)
        );
        crate::ui::theme::with_mode(crate::ui::theme::ThemeMode::Light, || {
            assert_eq!(
                brighten_color(Color::Rgb(240, 240, 240)),
                Color::Rgb(222, 222, 222)
            );
        });
    }

    #[test]
    fn highlight_code_snippet_lines_uses_file_extension_and_keeps_multiline_state() {
        let ss = crate::markdown::syntax::syntax_set();
        let theme = crate::markdown::syntax::default_theme();
        let snippet = vec![
            "/* block comment".to_string(),
            "   still comment */".to_string(),
            "if found := ok; found {".to_string(),
        ];

        let lines = highlight_code_snippet_lines(
            "exporter/logs.go?plain=1",
            &snippet,
            345,
            Some(347),
            ss,
            &theme,
        );
        assert_eq!(lines.len(), 3);

        // Multi-line comment continuation shares the comment foreground color.
        let comment_fg = lines[0].spans[3].style.fg;
        assert_eq!(lines[1].spans[3].style.fg, comment_fg);

        // Go code line has distinct syntax colors (e.g. keyword vs identifier) and differs from comment.
        let code_fgs: std::collections::HashSet<_> = lines[2].spans[3..]
            .iter()
            .filter(|s| !s.content.trim().is_empty())
            .filter_map(|s| s.style.fg)
            .collect();
        assert!(
            code_fgs.len() >= 2,
            "expected multiple syntax colors, got: {:?}",
            lines[2].spans
        );
        assert_ne!(lines[2].spans[3].style.fg, comment_fg);
    }

    #[test]
    fn highlight_code_snippet_lines_falls_back_to_code_fg_for_plain_text() {
        let ss = crate::markdown::syntax::syntax_set();
        let theme = crate::markdown::syntax::default_theme();
        let snippet = vec!["plain line".to_string()];

        let lines = highlight_code_snippet_lines("NOTES.unknownext", &snippet, 1, None, ss, &theme);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans[3].content.as_ref(), "plain line");
        assert_eq!(
            lines[0].spans[3].style.fg,
            Some(crate::ui::theme::code_block_fg())
        );
    }

    #[test]
    fn word_diff_emphasis_preserves_syntax_foreground_colors() {
        let app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let syntax = find_syntax("file.rs", app.syntax_set());
        let old = "let count = 10;";
        let new = "let count = \"hello\";";
        let plain = highlight_content(new, syntax, &app, Some(bg_added()));
        let word_diff = highlight_with_word_diff(new, old, true, syntax, &app, None);

        let expected_str_fg = plain
            .iter()
            .find(|s| s.content.contains("hello"))
            .and_then(|s| s.style.fg);
        let emphasized_span = word_diff
            .iter()
            .find(|s| s.content.contains("hello"))
            .expect("emphasized literal span should exist");

        assert_eq!(emphasized_span.style.bg, Some(bg_added_emph()));
        assert_eq!(
            emphasized_span.style.fg, expected_str_fg,
            "word-diff emphasis should keep syntax foreground color instead of flattening to theme fg"
        );
    }

    #[test]
    fn precompute_file_highlights_with_source_preserves_multiline_comment_across_hunks() {
        let ss = crate::markdown::syntax::syntax_set();
        let theme = crate::markdown::syntax::default_theme();
        let syntax = find_syntax("file.rs", ss);
        let source = "\
// single-line comment
fn normal() {}
/* multiline block comment
   line inside comment
   modified comment line
*/
fn after() {}";
        let hunks = vec![crate::types::DiffHunk {
            header: "@@ -5,1 +5,1 @@".into(),
            lines: vec![
                DiffLine::Removed("   old comment line".into()),
                DiffLine::Added("   modified comment line".into()),
            ],
        }];
        let annotated = crate::pipeline::annotate::annotate_diff(
            &hunks,
            &crate::moved::MovedCodeMap::empty(),
            0,
            &[],
            &[],
            "file.rs",
            false,
            None,
        );
        let cold = precompute_file_highlights(&annotated, syntax, ss, &theme);
        let warmed =
            precompute_file_highlights_with_source(&annotated, syntax, ss, &theme, Some(source));

        let mut comment_hl = HighlightLines::new(syntax, &theme);
        let comment_fg = comment_hl
            .highlight_line("/* inside */", ss)
            .unwrap()
            .into_iter()
            .find(|(_, t)| t.contains("inside"))
            .unwrap()
            .0
            .foreground;

        // Index 1 is Removed, index 2 is Added inside the multiline block comment.
        let warmed_removed_fg = warmed[1]
            .iter()
            .find(|(_, t)| t.contains("old"))
            .unwrap()
            .0
            .foreground;
        let warmed_added_fg = warmed[2]
            .iter()
            .find(|(_, t)| t.contains("modified"))
            .unwrap()
            .0
            .foreground;
        let cold_added_fg = cold[2]
            .iter()
            .find(|(_, t)| t.contains("modified"))
            .unwrap()
            .0
            .foreground;

        assert_eq!(warmed_removed_fg, comment_fg);
        assert_eq!(warmed_added_fg, comment_fg);
        assert_ne!(
            cold_added_fg, comment_fg,
            "without source warmup, syntect loses multiline comment state"
        );
    }

    #[test]
    fn diff_context_lines_are_gently_dimmed_relative_to_changed_lines() {
        let app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let syntax = find_syntax("file.rs", app.syntax_set());
        let ctx_line = diff_line_to_line(
            &DiffLine::Context("let value = 42;".into()),
            None,
            syntax,
            &app,
            false,
            false,
            false,
            None,
            false,
        );
        let added_line = diff_line_to_line(
            &DiffLine::Added("let value = 42;".into()),
            None,
            syntax,
            &app,
            false,
            false,
            false,
            None,
            false,
        );
        let luma = |c: Color| match c {
            Color::Rgb(r, g, b) => r as u32 * 299 + g as u32 * 587 + b as u32 * 114,
            _ => 0,
        };
        let ctx_fg = ctx_line.spans[0].style.fg.unwrap();
        let added_fg = added_line.spans[0].style.fg.unwrap();
        assert!(
            luma(ctx_fg) < luma(added_fg),
            "expected context fg {ctx_fg:?} to be softer than added fg {added_fg:?}"
        );
    }
}
