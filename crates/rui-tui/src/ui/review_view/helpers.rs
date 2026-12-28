pub(super) use crate::markdown::wrap_line;

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use std::collections::HashMap;

use crate::moved::{MovedBlock, MovedPair};
use crate::pipeline::types::AnnotatedLineKind;
use crate::types::DiffFile;
#[cfg(test)]
use crate::types::{CommentThread, PendingReviewComment};

pub(super) const FILE_LIST_PCT: u16 = 20;

const REACTION_EMOJI: &[(&str, &str)] = &[
    ("+1", "\u{1f44d}"),
    ("-1", "\u{1f44e}"),
    ("laugh", "\u{1f604}"),
    ("hooray", "\u{1f389}"),
    ("confused", "\u{1f615}"),
    ("heart", "\u{2764}\u{fe0f}"),
    ("rocket", "\u{1f680}"),
    ("eyes", "\u{1f440}"),
];

/// Build a card-style header line: `╭ @author ──fill── date ──`
pub(super) fn card_header(author: &str, date: &str, total_width: usize) -> Line<'static> {
    let author_part = format!("@{author}");
    let date_part = format!(" {date} ");
    let used = 2 + display_width(&author_part) + 1 + display_width(&date_part) + 2;
    let fill_len = total_width.saturating_sub(used);
    let fill = "─".repeat(fill_len);
    Line::from(vec![
        Span::styled(
            "╭ ",
            Style::default().fg(super::syntax::fg_comment_border()),
        ),
        Span::styled(
            author_part,
            Style::default()
                .fg(super::syntax::fg_comment_header())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {fill} "),
            Style::default().fg(super::syntax::fg_comment_border()),
        ),
        Span::styled(
            date_part,
            Style::default().fg(crate::ui::theme::dark_gray()),
        ),
        Span::styled(
            "──",
            Style::default().fg(super::syntax::fg_comment_border()),
        ),
    ])
}

#[allow(dead_code)]
pub(super) fn contains_case_insensitive(haystack: &str, needle: &str) -> bool {
    contains_case_insensitive_lower(haystack, &needle.to_lowercase())
}

pub(super) fn contains_case_insensitive_lower(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.len() > haystack.len() {
        return false;
    }
    if needle_lower.is_ascii() && haystack.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

/// Truncate a moved-code gutter label (e.g. "→filename") to fit within `width` display columns.
#[cfg(test)]
pub(super) fn fit_moved_label(label: &str, width: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    let w = UnicodeWidthStr::width(label);
    if w <= width {
        format!("{label:>width$}")
    } else if width == 0 {
        String::new()
    } else {
        let mut result = String::new();
        let mut used = 0;
        for ch in label.chars() {
            let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + cw + 1 > width {
                break;
            }
            result.push(ch);
            used += cw;
        }
        result.push('…');
        used += 1;
        let pad = width.saturating_sub(used);
        format!("{}{result}", " ".repeat(pad))
    }
}

/// Right-align a collapsed-fold gutter marker within the line-number column.
pub(super) fn fold_placeholder_gutter(ln_col_width: u16) -> String {
    let width = ln_col_width as usize;
    if width == 0 {
        return String::new();
    }
    let chevron = crate::ui::icons::group_chevron(true);
    // Prefer ` ▸` with trailing space when width >= 3, else right-align `▸`.
    if width >= 3 {
        let pad = width - 2;
        format!("{:>pad$}{chevron} ", "")
    } else if width == 2 {
        format!("{chevron} ")
    } else {
        chevron.to_string()
    }
}

/// Gutter for signal peeks: small fold marker plus the peek line number when it fits.
pub(super) fn fold_peek_gutter(ln_col_width: u16, line_no: Option<u64>) -> String {
    let width = ln_col_width as usize;
    if width == 0 {
        return String::new();
    }
    let Some(n) = line_no else {
        return fold_placeholder_gutter(ln_col_width);
    };
    let chevron = crate::ui::icons::group_chevron(true);
    if width == 1 {
        return chevron.to_string();
    }
    if width == 2 {
        return format!("{chevron} ");
    }
    // `▸{number} ` fitting in `width` (marker + number budget + trailing space).
    let num_budget = width - 2;
    let num = n.to_string();
    if num.len() > num_budget {
        return fold_placeholder_gutter(ln_col_width);
    }
    format!("{chevron}{num:>num_budget$} ")
}

/// Style for a fold placeholder row. Cursor takes priority over fold tint.
pub(super) fn fold_placeholder_style(is_cursor: bool) -> Style {
    if is_cursor {
        Style::default()
            .fg(super::syntax::fg_fold())
            .bg(super::syntax::cursor_bg())
    } else {
        Style::default()
            .fg(super::syntax::fg_fold())
            .bg(super::syntax::bg_fold())
    }
}

/// Quiet style for signal-fold peek text (emphasis lives in the gutter bar).
pub(super) fn fold_peek_style(is_cursor: bool) -> Style {
    if is_cursor {
        Style::default()
            .fg(super::syntax::fg_fold())
            .bg(super::syntax::cursor_bg())
    } else {
        Style::default().fg(super::syntax::fg_fold())
    }
}

/// Line-number style for signal-fold peeks (marker only; not brightly emphasized).
pub(super) fn fold_peek_gutter_style(is_cursor: bool) -> Style {
    if is_cursor {
        Style::default()
            .fg(super::syntax::fg_fold())
            .bg(super::syntax::cursor_bg())
    } else {
        Style::default().fg(super::syntax::fg_fold())
    }
}

/// Leftmost color-bar entry for a signal-fold peek row.
pub(super) fn fold_peek_bar_colors() -> (Color, Color, &'static str) {
    (super::syntax::fg_fold(), super::syntax::bg_fold(), "█")
}

pub(super) fn moved_block_marker(is_start: bool, is_end: bool) -> &'static str {
    match (is_start, is_end) {
        (true, true) => "•",
        (true, false) => "╭",
        (false, true) => "╰",
        (false, false) => "│",
    }
}

pub(super) fn moved_line_no_marker(
    file_index: usize,
    kind: AnnotatedLineKind,
    partner: &MovedPair,
) -> Option<&'static str> {
    if partner.partner_file_index == file_index {
        return None;
    }

    Some(match kind {
        AnnotatedLineKind::Removed => "←",
        AnnotatedLineKind::Added => "→",
        _ => return None,
    })
}

pub(super) fn display_width(s: &str) -> usize {
    use unicode_width::UnicodeWidthStr;
    UnicodeWidthStr::width(s)
}

pub(super) fn truncate_str(s: &str, max_width: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    if display_width(s) <= max_width {
        return s.to_string();
    }
    let mut w = 0;
    let mut truncated = String::new();
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > max_width.saturating_sub(1) {
            break;
        }
        truncated.push(ch);
        w += cw;
    }
    format!("{truncated}…")
}

pub(super) fn moved_block_label(
    kind: AnnotatedLineKind,
    current_path: &str,
    partner_path: &str,
    block: &MovedBlock,
) -> String {
    let direction = match kind {
        AnnotatedLineKind::Added => "from",
        AnnotatedLineKind::Removed => "to",
        _ => "with",
    };
    let line_span = if block.partner_start_line == block.partner_end_line {
        format!("L{}", block.partner_start_line)
    } else {
        format!("L{}-{}", block.partner_start_line, block.partner_end_line)
    };
    let similarity_suffix = if block.similarity_percent < 100 {
        format!(" {}%", block.similarity_percent)
    } else {
        String::new()
    };

    let moved = crate::ui::icons::moved_symbol();
    if current_path == partner_path {
        format!(
            "{moved} Moved {direction} {line_span} ({} lines){similarity_suffix}",
            block.line_count
        )
    } else {
        let partner_name = partner_path.rsplit('/').next().unwrap_or(partner_path);
        let details = if block.similarity_percent < 100 {
            format!(
                " ({} lines, {}%)",
                block.line_count, block.similarity_percent
            )
        } else {
            format!(" ({} lines)", block.line_count)
        };
        format!("{moved} Moved {direction} {partner_name}:{line_span}{details}")
    }
}

/// Truncate a path keeping the first segment and as many trailing segments as possible.
/// e.g. "web/app/example-web/src/app/(private)/(admin)/(isolated)/foo/" → "web/app/…/(isolated)/foo/"
pub(super) fn truncate_path(s: &str, max_width: usize) -> String {
    if display_width(s) <= max_width {
        return s.to_string();
    }
    let segments: Vec<&str> = s.split('/').filter(|seg| !seg.is_empty()).collect();
    if segments.len() <= 2 {
        return truncate_str(s, max_width);
    }
    let trailing_slash = if s.ends_with('/') { "/" } else { "" };
    let first = segments[0];
    let ellipsis = "/…/";
    let overhead = display_width(first) + display_width(ellipsis) + display_width(trailing_slash);
    if overhead >= max_width {
        return truncate_str(s, max_width);
    }
    let budget = max_width - overhead;
    let mut tail_parts: Vec<&str> = Vec::new();
    let mut tail_len = 0;
    for &seg in segments[1..].iter().rev() {
        let seg_w = display_width(seg);
        let added = if tail_parts.is_empty() {
            seg_w
        } else {
            seg_w + 1
        };
        if tail_len + added > budget {
            break;
        }
        tail_parts.push(seg);
        tail_len += added;
    }
    tail_parts.reverse();
    if tail_parts.is_empty() {
        return truncate_str(s, max_width);
    }
    format!("{first}{ellipsis}{}{trailing_slash}", tail_parts.join("/"))
}

pub(super) fn display_file_path(file: &DiffFile, basename_only: bool) -> String {
    let new_path = if basename_only {
        file.path.rsplit('/').next().unwrap_or(&file.path)
    } else {
        &file.path
    };
    if file.status != "renamed" {
        return new_path.to_string();
    }
    let Some(previous) = file.previous_path.as_ref() else {
        return new_path.to_string();
    };
    let old_path = if basename_only {
        previous.rsplit('/').next().unwrap_or(previous)
    } else {
        previous.as_str()
    };
    format!("{old_path} → {new_path}")
}

pub(super) fn reaction_summary_spans(
    reactions: &HashMap<String, u64>,
) -> Option<Vec<Span<'static>>> {
    if reactions.is_empty() {
        return None;
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    for &(key, emoji) in REACTION_EMOJI {
        if let Some(&count) = reactions.get(key) {
            if !spans.is_empty() {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(
                format!("{emoji}{count}"),
                Style::default().fg(crate::ui::theme::reaction_fg()),
            ));
        }
    }

    if spans.is_empty() { None } else { Some(spans) }
}

pub(super) fn line_display_width(line: &Line<'_>) -> usize {
    use unicode_width::UnicodeWidthChar;
    line.spans
        .iter()
        .flat_map(|span| span.content.chars())
        .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
        .sum()
}

/// Scroll `line` horizontally by `offset` columns and clip to `max_width`,
/// returning `(clipped_line, has_right_overflow)`.
///
/// Adds subtle `◂`/`▸` edge cues when characters extend past the viewport.
pub(super) fn clip_line_horizontal(
    line: Line<'static>,
    offset: usize,
    max_width: usize,
) -> (Line<'static>, bool) {
    use unicode_width::UnicodeWidthChar;

    if max_width == 0 {
        return (Line::default(), false);
    }
    let scrolled = scroll_line_horizontal(line, offset);
    let scrolled_width = line_display_width(&scrolled);
    let has_left = offset > 0 && scrolled_width > 0;
    let has_right = scrolled_width > max_width;

    if !has_left && !has_right {
        return (scrolled, false);
    }

    let first_bg = scrolled.spans.first().and_then(|s| s.style.bg);

    let mut work = if has_left {
        let mut left_style = Style::default().fg(crate::ui::theme::cyan());
        if let Some(bg) = first_bg {
            left_style = left_style.bg(bg);
        }
        if max_width == 1 {
            return (Line::from(Span::styled("◂", left_style)), has_right);
        }
        let trimmed = scroll_line_horizontal(scrolled, 1);
        let mut spans = vec![Span::styled("◂", left_style)];
        spans.extend(trimmed.spans);
        Line::from(spans)
    } else {
        scrolled
    };

    if has_right {
        let budget = max_width.saturating_sub(1);
        let mut kept: Vec<Span<'static>> = Vec::new();
        let mut used = 0usize;
        let mut overflow_bg: Option<Color> = None;
        let mut clipped = false;
        for span in work.spans {
            if used >= budget {
                overflow_bg = overflow_bg.or(span.style.bg);
                break;
            }
            let mut buf = String::new();
            for ch in span.content.chars() {
                let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
                if used + cw > budget {
                    overflow_bg = span.style.bg;
                    clipped = true;
                    break;
                }
                buf.push(ch);
                used += cw;
            }
            if !buf.is_empty() {
                kept.push(Span::styled(buf, span.style));
            }
            if clipped {
                break;
            }
        }
        let right_bg = overflow_bg.or_else(|| kept.last().and_then(|s| s.style.bg));
        if used < budget {
            let mut pad_style = Style::default();
            if let Some(bg) = right_bg {
                pad_style = pad_style.bg(bg);
            }
            kept.push(Span::styled(" ".repeat(budget - used), pad_style));
        }
        let mut right_style = Style::default().fg(crate::ui::theme::text_muted());
        if let Some(bg) = right_bg {
            right_style = right_style.bg(bg);
        }
        kept.push(Span::styled("▸", right_style));
        work = Line::from(kept);
    }

    (work, has_right)
}

pub(super) fn scroll_line_horizontal(line: Line<'static>, offset: usize) -> Line<'static> {
    use unicode_width::UnicodeWidthChar;
    if offset == 0 {
        return line;
    }
    let mut remaining = offset;
    let mut new_spans = Vec::new();
    for span in line.spans {
        let span_w: usize = span
            .content
            .chars()
            .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
            .sum();
        if remaining >= span_w {
            remaining -= span_w;
            continue;
        }
        if remaining > 0 {
            let mut skip_w = 0;
            let mut skip_bytes = 0;
            let mut pad_spaces = 0;
            for ch in span.content.chars() {
                let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
                if skip_w + cw > remaining {
                    skip_bytes += ch.len_utf8();
                    pad_spaces = (skip_w + cw) - remaining;
                    break;
                }
                skip_w += cw;
                skip_bytes += ch.len_utf8();
                if skip_w == remaining {
                    break;
                }
            }
            remaining = 0;
            let rest = &span.content[skip_bytes..];
            if pad_spaces > 0 || !rest.is_empty() {
                let text = if pad_spaces > 0 {
                    format!("{}{rest}", " ".repeat(pad_spaces))
                } else {
                    rest.to_string()
                };
                new_spans.push(Span::styled(text, span.style));
            }
        } else {
            new_spans.push(span);
        }
    }
    Line::from(new_spans)
}

/// Extract function/context hint from hunk header.
/// e.g. "@@ -10,5 +10,8 @@ fn some_function()" -> "fn some_function()"
pub(super) fn hunk_func_name(header: &str) -> &str {
    // Find the closing "@@" after the line range part
    if let Some(rest) = header.strip_prefix("@@ ")
        && let Some(pos) = rest.find("@@")
    {
        let after = &rest[pos + 2..];
        let trimmed = after.trim();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    ""
}

pub(super) fn hunk_review_hint_label(hunk: &crate::types::DiffHunk) -> Option<&'static str> {
    let raw = crate::types::hunk_change_counts(hunk);
    let filtered = crate::types::hunk_change_counts_ignoring_whitespace(hunk);
    let raw_total = raw.0 + raw.1;
    let filtered_total = filtered.0 + filtered.1;

    if raw_total == 0 || filtered_total == raw_total {
        None
    } else if filtered_total == 0 {
        Some("ws")
    } else {
        Some("mixed-ws")
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn hunk_header_line_with_badge(
    header: &str,
    width: u16,
    breadcrumb: Option<&str>,
    badge: Option<&str>,
) -> Line<'static> {
    hunk_header_line_with_badge_and_gap(header, width, breadcrumb, badge, None)
}

pub(super) fn hunk_header_line_with_badge_and_gap(
    header: &str,
    width: u16,
    breadcrumb: Option<&str>,
    badge: Option<&str>,
    hidden_gap: Option<usize>,
) -> Line<'static> {
    let w = width as usize;
    if w == 0 {
        return Line::default();
    }
    let func = breadcrumb.unwrap_or_else(|| hunk_func_name(header));
    let func = match badge {
        Some(badge) if !func.is_empty() => format!("{func} [{badge}]"),
        Some(badge) => format!("[{badge}]"),
        _ => func.to_string(),
    };
    let sep_style = Style::default()
        .fg(super::syntax::fg_hunk_sep())
        .bg(super::syntax::bg_hunk_header());
    let gap_label = hidden_gap.filter(|&n| n > 0).map(|n| {
        if n == 1 {
            " ⋯ 1 line ──".to_string()
        } else {
            format!(" ⋯ {n} lines ──")
        }
    });
    let mut spans = Vec::new();
    if func.is_empty() {
        if let Some(gap) = gap_label
            && display_width(&gap) + 2 <= w
        {
            let fill_w = w.saturating_sub(display_width(&gap));
            spans.push(Span::styled("─".repeat(fill_w), sep_style));
            spans.push(Span::styled(
                gap,
                Style::default()
                    .fg(super::syntax::fg_fold())
                    .bg(super::syntax::bg_hunk_header()),
            ));
        } else {
            spans.push(Span::styled("─".repeat(w), sep_style));
        }
    } else {
        // ── fn some_function() ────────── ⋯ 17 lines ──
        let prefix = "── ";
        let suffix = " ";
        let prefix_w = display_width(prefix);
        let suffix_w = display_width(suffix);
        if w <= prefix_w {
            return Line::from(Span::styled("─".repeat(w), sep_style));
        }
        if let Some(gap) = gap_label {
            let gap_w = display_width(&gap);
            if prefix_w + 1 + suffix_w + 2 + gap_w <= w {
                let max_func_w = w - prefix_w - suffix_w - 2 - gap_w;
                let fitted_func = truncate_str(&func, max_func_w);
                let fill_w =
                    w.saturating_sub(prefix_w + display_width(&fitted_func) + suffix_w + gap_w);
                spans.push(Span::styled(prefix.to_string(), sep_style));
                spans.push(Span::styled(
                    fitted_func,
                    Style::default()
                        .fg(super::syntax::fg_hunk_func())
                        .bg(super::syntax::bg_hunk_header()),
                ));
                spans.push(Span::styled(
                    format!("{suffix}{}", "─".repeat(fill_w)),
                    sep_style,
                ));
                spans.push(Span::styled(
                    gap,
                    Style::default()
                        .fg(super::syntax::fg_fold())
                        .bg(super::syntax::bg_hunk_header()),
                ));
                return Line::from(spans);
            }
        }
        let max_func_w = w.saturating_sub(prefix_w + suffix_w);
        let fitted_func = truncate_str(&func, max_func_w);
        let used = prefix_w + display_width(&fitted_func);
        let rest_w = w.saturating_sub(used);
        spans.push(Span::styled(prefix.to_string(), sep_style));
        spans.push(Span::styled(
            fitted_func,
            Style::default()
                .fg(super::syntax::fg_hunk_func())
                .bg(super::syntax::bg_hunk_header()),
        ));
        if rest_w > 0 {
            let fill = "─".repeat(rest_w.saturating_sub(suffix_w));
            spans.push(Span::styled(format!("{suffix}{fill}"), sep_style));
        }
    }
    Line::from(spans)
}

pub(super) fn cursor_highlight_line(line: Line<'static>) -> Line<'static> {
    let spans: Vec<Span<'static>> = line
        .spans
        .into_iter()
        .map(|span| {
            let new_bg = match span.style.bg {
                Some(color) => super::syntax::brighten_color(color),
                None => super::syntax::cursor_bg(),
            };
            Span::styled(span.content, span.style.bg(new_bg))
        })
        .collect();
    Line::from(spans)
}

pub(super) fn selection_highlight_line(line: Line<'static>, sel_bg: Color) -> Line<'static> {
    let spans: Vec<Span<'static>> = line
        .spans
        .into_iter()
        .map(|span| Span::styled(span.content, span.style.bg(sel_bg)))
        .collect();
    Line::from(spans)
}

pub(super) fn diff_search_line(app: &crate::app::App) -> Line<'static> {
    let editing = app.is_diff_search_editing();
    let mut spans = vec![crate::ui::popup::search_prompt_span()];
    spans.extend(crate::ui::popup::input_spans(
        app.diff_search_query(),
        editing.then(|| app.diff_search_cursor()),
    ));
    if !editing {
        spans.push(Span::styled(
            "  (n/N: next/prev, Esc: clear)",
            crate::ui::theme::muted(),
        ));
    }
    Line::from(spans)
}

#[allow(dead_code)]
pub(super) fn find_search_ranges(text: &str, query: &str) -> Vec<(usize, usize)> {
    find_search_ranges_lower(text, &query.to_lowercase())
}

/// Slice `text` by byte offsets that were computed elsewhere.
///
/// Highlight and emphasis ranges are produced by code that walks a different
/// string (lowercased text, token boundaries, a previous revision of the line).
/// Any drift there would otherwise split a multibyte character and abort the
/// process; drop the highlight instead.
pub(super) fn slice_on_boundary(text: &str, start: usize, end: usize) -> &str {
    if start >= end {
        return "";
    }
    text.get(start..end).unwrap_or("")
}

pub(super) fn find_search_ranges_lower(text: &str, query_lower: &str) -> Vec<(usize, usize)> {
    if query_lower.is_empty() {
        return Vec::new();
    }
    let text_lower = text.to_lowercase();
    // Offsets found in the lowercased text are applied to the original, so
    // every character must keep its byte length. Comparing totals lets a line
    // through when one character grows and another shrinks by the same amount.
    let length_preserved = text
        .chars()
        .all(|c| c.to_lowercase().map(char::len_utf8).sum::<usize>() == c.len_utf8());
    if !length_preserved {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut start = 0;
    while let Some(pos) = text_lower[start..].find(query_lower) {
        let abs_start = start + pos;
        let abs_end = abs_start + query_lower.len();
        ranges.push((abs_start, abs_end));
        start = abs_end;
    }
    ranges
}

pub(super) fn highlight_search_in_line(
    line: Line<'static>,
    query_lower: &str,
    focused: bool,
) -> Line<'static> {
    let full_text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let ranges = find_search_ranges_lower(&full_text, query_lower);
    if ranges.is_empty() {
        return line;
    }
    let highlight_style = if focused {
        Style::default()
            .bg(crate::ui::theme::search_inline_focused_bg())
            .fg(crate::ui::theme::search_inline_fg())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .bg(crate::ui::theme::search_inline_bg())
            .fg(crate::ui::theme::search_inline_fg())
    };
    let mut result = Vec::new();
    let mut byte_pos = 0;
    let mut ri = 0;
    for span in line.spans {
        let text = span.content.to_string();
        let span_end = byte_pos + text.len();
        let base_style = span.style;
        let mut cur = byte_pos;
        while cur < span_end {
            while ri < ranges.len() && ranges[ri].1 <= cur {
                ri += 1;
            }
            if ri < ranges.len() && ranges[ri].0 <= cur {
                let seg_end = ranges[ri].1.min(span_end);
                let slice = slice_on_boundary(&text, cur - byte_pos, seg_end - byte_pos);
                if !slice.is_empty() {
                    result.push(Span::styled(slice.to_string(), highlight_style));
                }
                cur = seg_end;
            } else {
                let seg_end = if ri < ranges.len() {
                    ranges[ri].0.min(span_end)
                } else {
                    span_end
                };
                let slice = slice_on_boundary(&text, cur - byte_pos, seg_end - byte_pos);
                if !slice.is_empty() {
                    result.push(Span::styled(slice.to_string(), base_style));
                }
                cur = seg_end;
            }
        }
        byte_pos = span_end;
    }
    Line::from(result)
}

/// Format duration between two ISO8601 timestamps as a human-readable string.
pub(super) fn format_duration(started: &str, completed: &str) -> String {
    let Some(end) = crate::github::client::parse_github_timestamp_unix_seconds(completed) else {
        return String::new();
    };
    format_duration_until(started, end)
}

pub(super) fn format_duration_until(started: &str, end: i64) -> String {
    let Some(start) = crate::github::client::parse_github_timestamp_unix_seconds(started) else {
        return String::new();
    };
    let secs = end.saturating_sub(start).max(0);
    if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        let m = secs / 60;
        let s = secs % 60;
        if s > 0 {
            format!("{m}m {s:02}s")
        } else {
            format!("{m}m")
        }
    } else {
        format!("{secs}s")
    }
}

#[cfg(test)]
pub(super) fn comment_item_count(thread: &CommentThread, wrap_width: usize) -> usize {
    let mut count = 2; // top + bottom borders
    for (ci, comment) in thread.comments.iter().enumerate() {
        if ci > 0 {
            count += 1;
        }
        count += 1; // header
        let bar_width = if ci > 0 { 4 } else { 2 };
        let body_width = wrap_width.saturating_sub(bar_width);
        count += super::markdown::markdown_line_count(&comment.body, body_width);
        if !comment.reactions.is_empty() {
            count += 2;
        }
    }
    count
}

#[cfg(test)]
pub(super) fn pending_item_count(comment: &PendingReviewComment, wrap_width: usize) -> usize {
    let body_width = wrap_width.saturating_sub(2);
    // top border + header + body lines + bottom border
    2 + 1 + super::markdown::markdown_line_count(&comment.body, body_width)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn file_summary_stats(file: &crate::types::DiffFile) -> String {
    if file.added > 0 || file.removed > 0 {
        format!("+{} -{}", file.added, file.removed)
    } else {
        String::new()
    }
}

/// Inputs for the styled file-header line in the diff panel.
pub(super) struct DiffFileTitleMeta<'a> {
    pub path: &'a str,
    pub viewed: bool,
    pub added: usize,
    pub removed: usize,
    pub status: &'a str,
    pub unresolved_comments: usize,
    pub ci_annotations: usize,
    pub search_label: Option<&'a str>,
}

/// Count unresolved review threads for a file path (and optional rename source).
///
/// When `hide_resolved` is true, matches diff visibility by also excluding outdated
/// threads (`annotate::build_comment_index_map`).
pub(super) fn unresolved_comment_count_for_file(
    comments: &std::collections::HashMap<String, Vec<crate::types::CommentThread>>,
    path: &str,
    previous_path: Option<&str>,
    hide_resolved: bool,
) -> usize {
    let visible = |t: &crate::types::CommentThread| {
        if hide_resolved {
            !t.is_resolved && !t.is_outdated
        } else {
            !t.is_resolved
        }
    };
    let count_path = |p: &str| {
        comments
            .get(p)
            .map(|threads| threads.iter().filter(|t| visible(t)).count())
            .unwrap_or(0)
    };
    let mut total = count_path(path);
    if let Some(prev) = previous_path
        && prev != path
    {
        total += count_path(prev);
    }
    total
}

/// Count CI annotations for a file path (and optional rename source).
pub(super) fn ci_annotation_count_for_file(
    ci_map: &crate::pipeline::ci::CiAnnotationMap,
    path: &str,
    previous_path: Option<&str>,
) -> usize {
    let count_path = |p: &str| ci_map.get(p).map(|anns| anns.len()).unwrap_or(0);
    let mut total = count_path(path);
    if let Some(prev) = previous_path
        && prev != path
    {
        total += count_path(prev);
    }
    total
}

/// Styled file-header line for the diff panel.
///
/// Layout: ` ✓ path/to/file.go R ●2 ✗3                                +5 -1`
/// Uses the same status, comment, and CI markers as the file list so both panes scan identically.
pub(super) fn diff_file_title_line(meta: DiffFileTitleMeta<'_>, width: usize) -> Line<'static> {
    let mut meta_spans: Vec<Span<'static>> = Vec::new();
    if let Some((badge, color)) = file_status_badge(meta.status) {
        meta_spans.push(Span::styled(
            format!(" {badge}"),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
    }
    if meta.unresolved_comments > 0 {
        meta_spans.push(Span::styled(
            format!(
                " {}{}",
                crate::ui::icons::unresolved_comment_symbol(),
                meta.unresolved_comments
            ),
            Style::default()
                .fg(super::syntax::fg_comment_header())
                .add_modifier(Modifier::BOLD),
        ));
    }
    if meta.ci_annotations > 0 {
        meta_spans.push(Span::styled(
            format!(
                " {}{}",
                crate::ui::icons::ci_symbol(crate::ui::icons::CiIconKind::Failure),
                meta.ci_annotations
            ),
            Style::default()
                .fg(crate::ui::theme::red())
                .add_modifier(Modifier::BOLD),
        ));
    }

    let mut right_spans: Vec<Span<'static>> = Vec::new();
    if let Some(label) = meta.search_label {
        right_spans.push(Span::styled(
            format!(" {label}"),
            Style::default().fg(crate::ui::theme::yellow()),
        ));
    }
    if meta.added > 0 || meta.removed > 0 {
        right_spans.push(Span::styled(
            format!(" +{}", meta.added),
            Style::default().fg(crate::ui::theme::green()),
        ));
        right_spans.push(Span::styled(
            format!(" -{}", meta.removed),
            Style::default().fg(crate::ui::theme::red()),
        ));
    }

    let leading_w = if meta.viewed { 3 } else { 1 };
    let meta_width: usize = meta_spans
        .iter()
        .map(|s| display_width(s.content.as_ref()))
        .sum();
    let right_width: usize = right_spans
        .iter()
        .map(|s| display_width(s.content.as_ref()))
        .sum();

    // leading inset/viewed mark + gap before right side
    let path_budget = width
        .saturating_sub(leading_w)
        .saturating_sub(meta_width)
        .saturating_sub(right_width)
        .saturating_sub(1);
    let path = truncate_str(meta.path, path_budget);
    let path_w = display_width(&path);
    let fill = width.saturating_sub(leading_w + path_w + meta_width + right_width);

    let mut spans = if meta.viewed {
        vec![
            Span::raw(" "),
            Span::styled(
                crate::ui::icons::check_marker(),
                Style::default()
                    .fg(crate::ui::theme::green())
                    .add_modifier(Modifier::BOLD),
            ),
        ]
    } else {
        vec![Span::raw(" ")]
    };
    spans.extend(styled_file_path_spans(&path));
    spans.extend(meta_spans);
    if fill > 0 {
        spans.push(Span::raw(" ".repeat(fill)));
    }
    spans.extend(right_spans);
    Line::from(spans)
}

/// Dim directory prefixes while keeping basenames bright and bold so the file
/// name jumps out immediately in the diff header.
fn styled_file_path_spans(path: &str) -> Vec<Span<'static>> {
    let dir_style = Style::default().fg(crate::ui::theme::text_muted());
    let name_style = Style::default()
        .fg(super::syntax::fg_diff_file_path())
        .add_modifier(Modifier::BOLD);
    let arrow_style = Style::default().fg(crate::ui::theme::cyan());

    let push_segment = |out: &mut Vec<Span<'static>>, segment: &str| {
        if let Some(slash) = segment.rfind('/') {
            let (dir, name) = segment.split_at(slash + 1);
            out.push(Span::styled(dir.to_string(), dir_style));
            if !name.is_empty() {
                out.push(Span::styled(name.to_string(), name_style));
            }
        } else {
            out.push(Span::styled(segment.to_string(), name_style));
        }
    };

    let mut spans = Vec::new();
    if let Some((old_path, new_path)) = path.split_once(" → ") {
        push_segment(&mut spans, old_path);
        spans.push(Span::styled(" → ", arrow_style));
        push_segment(&mut spans, new_path);
    } else {
        push_segment(&mut spans, path);
    }
    spans
}

fn file_status_badge(status: &str) -> Option<(&'static str, Color)> {
    match status.to_ascii_lowercase().as_str() {
        "added" => Some(("A", crate::ui::theme::green())),
        "removed" | "deleted" => Some(("D", crate::ui::theme::red())),
        "renamed" => Some(("R", crate::ui::theme::cyan())),
        _ => None,
    }
}

pub(super) struct DiffCommitContext<'a> {
    pub index: usize,
    pub total: usize,
    pub short_sha: &'a str,
    pub headline: &'a str,
}

fn path_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn format_file_list_brief(indices: &[usize], files: &[DiffFile], limit: usize) -> String {
    let mut names: Vec<&str> = indices
        .iter()
        .take(limit)
        .filter_map(|&idx| files.get(idx).map(|f| path_basename(&f.path)))
        .collect();
    names.dedup();
    let mut out = names.join(", ");
    if indices.len() > limit {
        out.push_str(&format!(" +{}", indices.len() - limit));
    }
    out
}

/// Optional 1-line comprehension strip rendered directly under the diff file header.
///
/// Priority:
/// 1. Single-commit walkthrough message (`commit 2/5 sha · headline`)
/// 2. Active cross-file jump trail (`trail: a.rs → b.rs → c.rs`)
/// 3. Enclosing control-flow context at cursor (`in: if ready › match event`)
/// 4. PR file relations (`uses` / `used by` / `moved ↔` / `test` or `impl` counterpart)
pub(super) fn diff_context_bar_line(
    commit: Option<DiffCommitContext<'_>>,
    trail_files: &[usize],
    control_context: Option<&str>,
    relations: &crate::review_overview::FileRelations,
    files: &[DiffFile],
    current_file_is_test: bool,
    width: usize,
) -> Option<Line<'static>> {
    if width < 8 {
        return None;
    }
    let dim = Style::default().fg(crate::ui::theme::dark_gray());
    let accent = Style::default().fg(crate::ui::theme::cyan());
    let label_style = Style::default().fg(crate::ui::theme::gray());

    if let Some(commit) = commit {
        let prefix = format!(
            " commit {}/{} {} ",
            commit.index + 1,
            commit.total,
            commit.short_sha
        );
        let right = if commit.total > 1 { " g</g> step " } else { "" };
        let prefix_w = display_width(&prefix);
        let right_w = display_width(right);
        let sep = if commit.headline.is_empty() {
            ""
        } else {
            "· "
        };
        let sep_w = display_width(sep);
        let headline_budget = width.saturating_sub(prefix_w + sep_w + right_w + 1);
        let headline = truncate_str(commit.headline.trim(), headline_budget);
        let used = prefix_w + sep_w + display_width(&headline) + right_w;
        let fill = width.saturating_sub(used);

        let mut spans = vec![Span::styled(
            prefix,
            Style::default().fg(crate::ui::theme::yellow()),
        )];
        if !headline.is_empty() {
            spans.push(Span::styled(sep, dim));
            spans.push(Span::styled(headline, label_style));
        }
        if fill > 0 {
            spans.push(Span::raw(" ".repeat(fill)));
        }
        if !right.is_empty() && used <= width {
            spans.push(Span::styled(right, dim));
        }
        return Some(Line::from(spans));
    }

    if trail_files.len() >= 2 {
        let names: Vec<&str> = trail_files
            .iter()
            .filter_map(|&idx| files.get(idx).map(|f| path_basename(&f.path)))
            .collect();
        if names.len() >= 2 {
            let prefix = " trail: ";
            let right = " Ctrl-o back ";
            let prefix_w = display_width(prefix);
            let right_w = display_width(right);
            let chain = names.join(" → ");
            let show_right = width > prefix_w + right_w + 12;
            let chain_budget = if show_right {
                width.saturating_sub(prefix_w + right_w + 1)
            } else {
                width.saturating_sub(prefix_w + 1)
            };
            let fitted = truncate_str(&chain, chain_budget);
            let used = prefix_w + display_width(&fitted) + if show_right { right_w } else { 0 };
            let fill = width.saturating_sub(used);
            let mut spans = vec![Span::styled(prefix, dim), Span::styled(fitted, accent)];
            if fill > 0 {
                spans.push(Span::raw(" ".repeat(fill)));
            }
            if show_right {
                spans.push(Span::styled(right, dim));
            }
            return Some(Line::from(spans));
        }
    }

    if let Some(ctrl) = control_context.filter(|c| !c.is_empty()) {
        let prefix = " in: ";
        let prefix_w = display_width(prefix);
        let counterpart_right = relations
            .counterpart
            .and_then(|idx| files.get(idx))
            .map(|file| {
                let kind = if current_file_is_test { "impl" } else { "test" };
                format!(" {kind}: {} (T) ", path_basename(&file.path))
            });
        let right = counterpart_right.as_deref().unwrap_or("");
        let right_w = display_width(right);
        let show_right = !right.is_empty() && width > prefix_w + right_w + 16;
        let ctrl_budget = if show_right {
            width.saturating_sub(prefix_w + right_w + 1)
        } else {
            width.saturating_sub(prefix_w + 1)
        };
        let fitted = truncate_str(ctrl, ctrl_budget);
        let used = prefix_w + display_width(&fitted) + if show_right { right_w } else { 0 };
        let fill = width.saturating_sub(used);
        let mut spans = vec![Span::styled(prefix, dim), Span::styled(fitted, accent)];
        if fill > 0 {
            spans.push(Span::raw(" ".repeat(fill)));
        }
        if show_right {
            spans.push(Span::styled(right.to_string(), dim));
        }
        return Some(Line::from(spans));
    }

    if relations.is_empty() {
        return None;
    }

    let mut segments: Vec<(String, String)> = Vec::new();
    if !relations.depends_on.is_empty() {
        segments.push((
            "uses: ".to_string(),
            format_file_list_brief(&relations.depends_on, files, 2),
        ));
    }
    if !relations.used_by.is_empty() {
        segments.push((
            "used by: ".to_string(),
            format_file_list_brief(&relations.used_by, files, 2),
        ));
    }
    if !relations.moved_with.is_empty() {
        segments.push((
            "moved ↔ ".to_string(),
            format!(
                "{} (m)",
                format_file_list_brief(&relations.moved_with, files, 2)
            ),
        ));
    }
    if let Some(counterpart_idx) = relations.counterpart
        && let Some(file) = files.get(counterpart_idx)
    {
        let label = if current_file_is_test {
            "impl: "
        } else {
            "test: "
        };
        segments.push((
            label.to_string(),
            format!("{} (T)", path_basename(&file.path)),
        ));
    }
    if segments.is_empty() {
        return None;
    }

    let mut spans = vec![Span::raw(" ")];
    let mut used = 1usize;
    for (idx, (label, value)) in segments.into_iter().enumerate() {
        let sep = if idx > 0 { "  ·  " } else { "" };
        let sep_w = display_width(sep);
        let label_w = display_width(&label);
        let value_w = display_width(&value);
        if used + sep_w + label_w + 4 > width {
            break;
        }
        if !sep.is_empty() {
            spans.push(Span::styled(sep, dim));
            used += sep_w;
        }
        spans.push(Span::styled(label, dim));
        used += label_w;
        let remaining = width.saturating_sub(used);
        let fitted = if value_w > remaining {
            truncate_str(&value, remaining)
        } else {
            value
        };
        used += display_width(&fitted);
        spans.push(Span::styled(fitted, label_style));
    }
    if spans.len() <= 1 {
        return None;
    }
    Some(Line::from(spans))
}

pub(super) fn app_diff_context_bar(app: &crate::app::App, width: usize) -> Option<Line<'static>> {
    let files = app.diff_files();
    let file = files.get(app.diff_file_index())?;
    let commit = match app.commit_range() {
        crate::types::CommitRange::Single(idx) => {
            app.pr_commits().get(*idx).map(|c| DiffCommitContext {
                index: *idx,
                total: app.pr_commits().len(),
                short_sha: &c.short_sha,
                headline: &c.message_headline,
            })
        }
        _ => None,
    };
    let trail = app.navigation_trail_files();
    let control = app.cursor_control_context();
    let relations = app.current_file_relations();
    diff_context_bar_line(
        commit,
        &trail,
        control.as_deref(),
        &relations,
        files,
        file.is_test,
        width,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Search offsets are computed on the lowercased text and then applied to
    /// the original, so they are only valid while lowercasing preserves byte
    /// lengths. Comparing totals is not enough: "İ" grows by one byte and "ẞ"
    /// shrinks by one, so a line holding both passes the total check while
    /// every offset after the "İ" is wrong.
    #[test]
    fn search_ranges_are_char_boundaries_when_case_folding_shifts_bytes() {
        let text = "İẞ";
        assert_eq!(text.len(), text.to_lowercase().len());

        for (start, end) in find_search_ranges_lower(text, "i") {
            assert!(
                text.is_char_boundary(start) && text.is_char_boundary(end),
                "range {start}..{end} splits a character of {text:?}"
            );
        }
    }

    #[test]
    fn highlighting_a_case_folding_shifted_line_does_not_panic() {
        let line = Line::from(vec![Span::raw("İẞ let value = 1;")]);

        let _ = highlight_search_in_line(line, "i", true);
    }

    #[test]
    fn fold_placeholder_gutter_contains_marker() {
        let g3 = fold_placeholder_gutter(3);
        assert!(g3.contains('▸'), "gutter={g3:?}");
        assert_eq!(g3.chars().count(), 3);

        let g5 = fold_placeholder_gutter(5);
        assert!(g5.contains('▸'), "gutter={g5:?}");
        assert_eq!(g5.chars().count(), 5);

        assert_eq!(fold_placeholder_gutter(1), "▸");
        assert_eq!(fold_placeholder_gutter(0), "");

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            assert_eq!(fold_placeholder_gutter(3), " \u{eab6} ");
            assert_eq!(fold_peek_gutter(5, Some(12)), "\u{eab6} 12 ");
        });
    }

    #[test]
    fn fold_peek_gutter_shows_marker_and_line_number() {
        assert_eq!(fold_peek_gutter(0, Some(10)), "");
        assert_eq!(fold_peek_gutter(1, Some(10)), "▸");
        assert_eq!(fold_peek_gutter(5, Some(413)), "▸413 ");
        assert_eq!(fold_peek_gutter(5, Some(12)), "▸ 12 ");
        assert_eq!(fold_peek_gutter(5, None), fold_placeholder_gutter(5));
        assert!(fold_peek_gutter(3, Some(9999)).contains('▸'));
    }

    #[test]
    fn fold_placeholder_style_uses_fold_colors_or_cursor_bg() {
        use super::super::syntax::{bg_fold, cursor_bg, fg_fold};

        let normal = fold_placeholder_style(false);
        assert_eq!(normal.fg, Some(fg_fold()));
        assert_eq!(normal.bg, Some(bg_fold()));

        let cursor = fold_placeholder_style(true);
        assert_eq!(cursor.fg, Some(fg_fold()));
        assert_eq!(cursor.bg, Some(cursor_bg()));
    }

    #[test]
    fn fold_peek_style_keeps_text_quiet() {
        use super::super::syntax::{cursor_bg, fg_fold};

        let normal = fold_peek_style(false);
        assert_eq!(normal.fg, Some(fg_fold()));
        assert_eq!(normal.bg, None);
        assert!(!normal.add_modifier.contains(Modifier::BOLD));

        let cursor = fold_peek_style(true);
        assert_eq!(cursor.fg, Some(fg_fold()));
        assert_eq!(cursor.bg, Some(cursor_bg()));
    }

    #[test]
    fn fold_peek_gutter_style_stays_muted() {
        use super::super::syntax::{cursor_bg, fg_fold};

        let normal = fold_peek_gutter_style(false);
        assert_eq!(normal.fg, Some(fg_fold()));
        assert_eq!(normal.bg, None);
        assert!(!normal.add_modifier.contains(Modifier::BOLD));

        let cursor = fold_peek_gutter_style(true);
        assert_eq!(cursor.fg, Some(fg_fold()));
        assert_eq!(cursor.bg, Some(cursor_bg()));
    }

    #[test]
    fn fold_peek_bar_colors_use_thick_fold_bar() {
        use super::super::syntax::{bg_fold, fg_fold};

        let (fg, bg, ch) = fold_peek_bar_colors();
        assert_eq!(fg, fg_fold());
        assert_eq!(bg, bg_fold());
        assert_eq!(ch, "█");
    }

    #[test]
    fn test_format_duration_seconds() {
        assert_eq!(
            format_duration("2024-01-15T12:00:00Z", "2024-01-15T12:00:45Z"),
            "45s"
        );
    }

    #[test]
    fn test_format_duration_minutes() {
        assert_eq!(
            format_duration("2024-01-15T12:00:00Z", "2024-01-15T12:02:31Z"),
            "2m 31s"
        );
    }

    #[test]
    fn test_format_duration_exact_minutes() {
        assert_eq!(
            format_duration("2024-01-15T12:00:00Z", "2024-01-15T12:05:00Z"),
            "5m"
        );
    }

    #[test]
    fn test_format_duration_hours() {
        assert_eq!(
            format_duration("2024-01-15T12:00:00Z", "2024-01-15T13:15:00Z"),
            "1h 15m"
        );
    }

    #[test]
    fn test_format_duration_across_month_boundary() {
        assert_eq!(
            format_duration("2024-01-31T23:59:00Z", "2024-02-01T00:01:00Z"),
            "2m"
        );
    }

    #[test]
    fn test_format_duration_invalid_input() {
        assert_eq!(format_duration("invalid", "2024-01-15T12:00:00Z"), "");
        assert_eq!(format_duration("2024-01-15T12:00:00Z", "bad"), "");
    }

    #[test]
    fn test_contains_case_insensitive_lower_ascii_match() {
        assert!(contains_case_insensitive_lower("Hello World", "hello"));
        assert!(contains_case_insensitive_lower("Hello World", "world"));
        assert!(contains_case_insensitive_lower("FooBarBaz", "obar"));
    }

    #[test]
    fn test_contains_case_insensitive_lower_non_ascii_match() {
        assert!(contains_case_insensitive_lower("Ünïcödé", "ünïcödé"));
        assert!(contains_case_insensitive_lower("Straße", "straße"));
    }

    #[test]
    fn test_contains_case_insensitive_lower_no_match() {
        assert!(!contains_case_insensitive_lower("Hello World", "xyz"));
        assert!(!contains_case_insensitive_lower("abc", "abcd"));
    }

    #[test]
    fn test_contains_case_insensitive_lower_needle_longer_than_haystack() {
        assert!(!contains_case_insensitive_lower("ab", "abc"));
        assert!(!contains_case_insensitive_lower("", "a"));
    }

    #[test]
    fn file_summary_stats_shows_only_change_counts() {
        use crate::types::{DiffFile, DiffHunk};
        let file = DiffFile {
            path: "test.rs".into(),
            previous_path: None,
            hunks: vec![
                DiffHunk {
                    header: "@@ -1,5 +1,7 @@ fn foo()".into(),
                    lines: vec![],
                },
                DiffHunk {
                    header: "@@ -10,3 +12,5 @@ fn bar()".into(),
                    lines: vec![],
                },
            ],
            viewed: false,
            generated: false,
            documentation: false,
            is_test: false,
            status: String::new(),
            added: 42,
            removed: 18,
            truncated: false,
            lock_file_summary: None,
            max_old_line: 0,
            max_new_line: 0,
        };
        assert_eq!(file_summary_stats(&file), "+42 -18");
    }

    #[test]
    fn file_summary_stats_empty_without_changes() {
        use crate::types::DiffFile;
        let file = DiffFile {
            path: "test.rs".into(),
            previous_path: None,
            hunks: vec![],
            viewed: false,
            generated: false,
            documentation: false,
            is_test: false,
            status: String::new(),
            added: 0,
            removed: 0,
            truncated: false,
            lock_file_summary: None,
            max_old_line: 0,
            max_new_line: 0,
        };
        assert_eq!(file_summary_stats(&file), "");
    }

    #[test]
    fn diff_file_title_line_emphasizes_path_and_colors_stats() {
        let line = diff_file_title_line(
            DiffFileTitleMeta {
                path: "src/main.rs",
                viewed: false,
                added: 5,
                removed: 1,
                status: "modified",
                unresolved_comments: 0,
                ci_annotations: 0,
                search_label: None,
            },
            40,
        );
        let joined: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(joined.starts_with(" src/main.rs"));
        let dir = line
            .spans
            .iter()
            .find(|s| s.content.as_ref() == "src/")
            .expect("directory span");
        assert_eq!(dir.style.fg, Some(crate::ui::theme::text_muted()));
        let basename = line
            .spans
            .iter()
            .find(|s| s.content.as_ref() == "main.rs")
            .expect("basename span");
        assert!(basename.style.add_modifier.contains(Modifier::BOLD));
        assert!(joined.contains("+5"));
        assert!(joined.contains("-1"));
        let plus = line
            .spans
            .iter()
            .find(|s| s.content.as_ref().contains("+5"))
            .expect("addition span");
        assert_eq!(plus.style.fg, Some(crate::ui::theme::green()));
        let minus = line
            .spans
            .iter()
            .find(|s| s.content.as_ref().contains("-1"))
            .expect("deletion span");
        assert_eq!(minus.style.fg, Some(crate::ui::theme::red()));
    }

    #[test]
    fn diff_file_title_line_includes_search_label() {
        let line = diff_file_title_line(
            DiffFileTitleMeta {
                path: "a.rs",
                viewed: false,
                added: 0,
                removed: 0,
                status: "modified",
                unresolved_comments: 0,
                ci_annotations: 0,
                search_label: Some("(1/3 matches)"),
            },
            40,
        );
        let joined: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(joined.contains("(1/3 matches)"));
    }

    #[test]
    fn diff_file_title_line_shows_viewed_and_unified_status_unresolved_and_ci() {
        let line = diff_file_title_line(
            DiffFileTitleMeta {
                path: "svc.go",
                viewed: true,
                added: 5,
                removed: 1,
                status: "renamed",
                unresolved_comments: 2,
                ci_annotations: 3,
                search_label: None,
            },
            80,
        );
        let joined: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(joined.starts_with(" ✓ svc.go"), "{joined}");
        assert!(joined.contains(" R "), "{joined}");
        assert!(joined.contains("●2"), "{joined}");
        assert!(joined.contains("✗3"), "{joined}");
        assert!(joined.contains("+5"), "{joined}");
        // Meta should sit next to the path, before the stats.
        let ren_pos = joined.find(" R ").unwrap();
        let unresolved_pos = joined.find("●2").unwrap();
        let ci_pos = joined.find("✗3").unwrap();
        let plus_pos = joined.find("+5").unwrap();
        assert!(ren_pos < unresolved_pos);
        assert!(unresolved_pos < ci_pos);
        assert!(ci_pos < plus_pos);

        let viewed = line
            .spans
            .iter()
            .find(|s| s.content.as_ref() == "✓ ")
            .expect("viewed marker");
        assert_eq!(viewed.style.fg, Some(crate::ui::theme::green()));

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let nerd_line = diff_file_title_line(
                DiffFileTitleMeta {
                    path: "svc.go",
                    viewed: true,
                    added: 5,
                    removed: 1,
                    status: "renamed",
                    unresolved_comments: 2,
                    ci_annotations: 3,
                    search_label: None,
                },
                80,
            );
            let nerd_joined: String = nerd_line.spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(nerd_joined.starts_with(" \u{eab2} svc.go"), "{nerd_joined}");
            assert!(nerd_joined.contains("\u{ec0a}2"), "{nerd_joined}");
            assert!(nerd_joined.contains("\u{ea76}3"), "{nerd_joined}");
        });

        let status = line
            .spans
            .iter()
            .find(|s| s.content.as_ref() == " R")
            .expect("status badge");
        assert_eq!(status.style.fg, Some(crate::ui::theme::cyan()));

        let unresolved = line
            .spans
            .iter()
            .find(|s| s.content.as_ref().contains("●2"))
            .expect("unresolved badge");
        assert_eq!(
            unresolved.style.fg,
            Some(super::super::syntax::fg_comment_header())
        );

        let ci = line
            .spans
            .iter()
            .find(|s| s.content.as_ref().contains("✗3"))
            .expect("ci badge");
        assert_eq!(ci.style.fg, Some(crate::ui::theme::red()));
    }

    #[test]
    fn diff_file_title_line_skips_zero_counts_and_modified_status() {
        let line = diff_file_title_line(
            DiffFileTitleMeta {
                path: "a.rs",
                viewed: false,
                added: 1,
                removed: 0,
                status: "modified",
                unresolved_comments: 0,
                ci_annotations: 0,
                search_label: None,
            },
            40,
        );
        let joined: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(!joined.contains('✓'));
        assert!(!joined.contains(" A "));
        assert!(!joined.contains(" D "));
        assert!(!joined.contains(" R "));
        assert!(!joined.contains('●'));
        assert!(!joined.contains('✗'));
    }

    #[test]
    fn styled_file_path_spans_dims_directory_and_bolds_basename() {
        let spans = styled_file_path_spans("crates/rui-tui/src/ui/theme.rs");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content, "crates/rui-tui/src/ui/");
        assert_eq!(spans[0].style.fg, Some(crate::ui::theme::text_muted()));
        assert_eq!(spans[1].content, "theme.rs");
        assert_eq!(
            spans[1].style.fg,
            Some(super::super::syntax::fg_diff_file_path())
        );
        assert!(spans[1].style.add_modifier.contains(Modifier::BOLD));

        let renamed = styled_file_path_spans("old/a.rs → new/b.rs");
        let joined: String = renamed.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(joined, "old/a.rs → new/b.rs");
    }

    #[test]
    fn file_status_badge_maps_known_statuses() {
        assert_eq!(
            file_status_badge("added"),
            Some(("A", crate::ui::theme::green()))
        );
        assert_eq!(
            file_status_badge("REMOVED"),
            Some(("D", crate::ui::theme::red()))
        );
        assert_eq!(
            file_status_badge("renamed"),
            Some(("R", crate::ui::theme::cyan()))
        );
        assert_eq!(file_status_badge("modified"), None);
    }

    #[test]
    fn unresolved_comment_count_for_file_includes_previous_path() {
        use crate::types::CommentThread;
        let mut comments = HashMap::new();
        comments.insert(
            "new.rs".into(),
            vec![CommentThread {
                node_id: "t1".into(),
                path: "new.rs".into(),
                line: Some(1),
                original_line: None,
                side: "RIGHT".into(),
                comments: vec![],
                is_resolved: false,
                is_outdated: false,
            }],
        );
        comments.insert(
            "old.rs".into(),
            vec![CommentThread {
                node_id: "t2".into(),
                path: "old.rs".into(),
                line: Some(2),
                original_line: None,
                side: "RIGHT".into(),
                comments: vec![],
                is_resolved: false,
                is_outdated: false,
            }],
        );
        assert_eq!(
            unresolved_comment_count_for_file(&comments, "new.rs", Some("old.rs"), true),
            2
        );
        assert_eq!(
            unresolved_comment_count_for_file(&comments, "new.rs", None, true),
            1
        );
    }

    #[test]
    fn unresolved_comment_count_excludes_outdated_when_hidden() {
        use crate::types::CommentThread;
        let mut comments = HashMap::new();
        comments.insert(
            "a.rs".into(),
            vec![
                CommentThread {
                    node_id: "open".into(),
                    path: "a.rs".into(),
                    line: Some(1),
                    original_line: None,
                    side: "RIGHT".into(),
                    comments: vec![],
                    is_resolved: false,
                    is_outdated: false,
                },
                CommentThread {
                    node_id: "outdated".into(),
                    path: "a.rs".into(),
                    line: Some(2),
                    original_line: None,
                    side: "RIGHT".into(),
                    comments: vec![],
                    is_resolved: false,
                    is_outdated: true,
                },
                CommentThread {
                    node_id: "resolved".into(),
                    path: "a.rs".into(),
                    line: Some(3),
                    original_line: None,
                    side: "RIGHT".into(),
                    comments: vec![],
                    is_resolved: true,
                    is_outdated: false,
                },
            ],
        );

        // Matches annotate visibility: hide_resolved also hides outdated.
        assert_eq!(
            unresolved_comment_count_for_file(&comments, "a.rs", None, true),
            1
        );
        // When hidden threads are shown, outdated unresolved still counts.
        assert_eq!(
            unresolved_comment_count_for_file(&comments, "a.rs", None, false),
            2
        );
    }

    #[test]
    fn test_fit_moved_label_fits() {
        // "→L42" (4 display cols) fits in width 5
        assert_eq!(fit_moved_label("→L42", 5), " →L42");
    }

    #[test]
    fn test_fit_moved_label_exact() {
        assert_eq!(fit_moved_label("→L42", 4), "→L42");
    }

    #[test]
    fn test_fit_moved_label_truncates() {
        // "→useHooks.ts" doesn't fit in width 5 → "→use…"
        assert_eq!(fit_moved_label("→useHooks.ts", 5), "→use…");
    }

    #[test]
    fn test_fit_moved_label_very_narrow() {
        // width 2: "→…"
        assert_eq!(fit_moved_label("→useHooks.ts", 2), "→…");
    }

    #[test]
    fn test_fit_moved_label_zero_width() {
        assert_eq!(fit_moved_label("→foo", 0), "");
    }

    #[test]
    fn moved_block_label_for_same_file_addition() {
        let block = MovedBlock {
            partner_file_index: 0,
            partner_start_line: 87,
            partner_end_line: 106,
            line_count: 8,
            similarity_percent: 100,
        };

        assert_eq!(
            moved_block_label(
                AnnotatedLineKind::Added,
                "src/caller_list.ts",
                "src/caller_list.ts",
                &block,
            ),
            "↕ Moved from L87-106 (8 lines)"
        );
    }

    #[test]
    fn moved_block_label_for_cross_file_removal() {
        let block = MovedBlock {
            partner_file_index: 1,
            partner_start_line: 42,
            partner_end_line: 45,
            line_count: 4,
            similarity_percent: 92,
        };

        assert_eq!(
            moved_block_label(
                AnnotatedLineKind::Removed,
                "src/old.rs",
                "src/new/location.rs",
                &block,
            ),
            "↕ Moved to location.rs:L42-45 (4 lines, 92%)"
        );

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            assert_eq!(
                moved_block_label(
                    AnnotatedLineKind::Removed,
                    "src/old.rs",
                    "src/new/location.rs",
                    &block,
                ),
                "\u{ebcb} Moved to location.rs:L42-45 (4 lines, 92%)"
            );
        });
    }

    #[test]
    fn moved_block_marker_for_single_line_block() {
        assert_eq!(moved_block_marker(true, true), "•");
    }

    #[test]
    fn moved_block_marker_for_block_start() {
        assert_eq!(moved_block_marker(true, false), "╭");
    }

    #[test]
    fn moved_block_marker_for_block_middle() {
        assert_eq!(moved_block_marker(false, false), "│");
    }

    #[test]
    fn moved_block_marker_for_block_end() {
        assert_eq!(moved_block_marker(false, true), "╰");
    }

    #[test]
    fn moved_line_no_marker_omits_same_file_move() {
        let partner = MovedPair {
            partner_file_index: 2,
            partner_line: 42,
            partner_diff_idx: 7,
        };

        assert_eq!(
            moved_line_no_marker(2, AnnotatedLineKind::Added, &partner),
            None
        );
    }

    #[test]
    fn moved_line_no_marker_points_left_for_cross_file_removal() {
        let partner = MovedPair {
            partner_file_index: 1,
            partner_line: 42,
            partner_diff_idx: 7,
        };

        assert_eq!(
            moved_line_no_marker(0, AnnotatedLineKind::Removed, &partner),
            Some("←")
        );
    }

    #[test]
    fn moved_line_no_marker_points_right_for_cross_file_addition() {
        let partner = MovedPair {
            partner_file_index: 1,
            partner_line: 42,
            partner_diff_idx: 7,
        };

        assert_eq!(
            moved_line_no_marker(0, AnnotatedLineKind::Added, &partner),
            Some("→")
        );
    }

    #[test]
    fn display_width_ascii() {
        assert_eq!(display_width("hello"), 5);
    }

    #[test]
    fn display_width_cjk() {
        assert_eq!(display_width("日本語"), 6);
    }

    #[test]
    fn display_width_mixed() {
        assert_eq!(display_width("hello日本語"), 11);
    }

    #[test]
    fn truncate_str_cjk() {
        // "日本語テスト" is 12 display cols; truncate to 7 should show "日本語…"
        let result = truncate_str("日本語テスト", 7);
        assert_eq!(result, "日本語…");
    }

    #[test]
    fn truncate_str_cjk_fits() {
        assert_eq!(truncate_str("日本語", 6), "日本語");
    }

    #[test]
    fn card_header_cjk_author() {
        let header = card_header("太郎", "2024-01-01", 40);
        // Should not panic and should produce a valid Line
        assert!(!header.spans.is_empty());
    }

    #[test]
    fn hunk_header_line_with_badge_includes_review_hint() {
        let line = hunk_header_line_with_badge("@@ -1,1 +1,1 @@ fn main()", 32, None, Some("ws"));
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert!(text.contains("fn main() [ws]"));
    }

    #[test]
    fn hunk_header_line_with_badge_shows_hint_without_function_name() {
        let line = hunk_header_line_with_badge("@@ -1,1 +1,1 @@", 24, None, Some("ws"));
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert!(text.contains("[ws]"));
    }

    #[test]
    fn display_file_path_for_rename_full_path() {
        use crate::types::DiffFile;
        let file = DiffFile {
            path: "docs/guides/frontend/testing.md".into(),
            previous_path: Some("docs/legacy/test-guide/README.md".into()),
            hunks: vec![],
            viewed: false,
            generated: false,
            documentation: false,
            is_test: false,
            status: "renamed".into(),
            added: 0,
            removed: 0,
            truncated: false,
            lock_file_summary: None,
            max_old_line: 0,
            max_new_line: 0,
        };
        assert_eq!(
            display_file_path(&file, false),
            "docs/legacy/test-guide/README.md → docs/guides/frontend/testing.md"
        );
    }

    #[test]
    fn display_file_path_for_rename_basename_only() {
        use crate::types::DiffFile;
        let file = DiffFile {
            path: "docs/guides/frontend/testing.md".into(),
            previous_path: Some("docs/legacy/test-guide/README.md".into()),
            hunks: vec![],
            viewed: false,
            generated: false,
            documentation: false,
            is_test: false,
            status: "renamed".into(),
            added: 0,
            removed: 0,
            truncated: false,
            lock_file_summary: None,
            max_old_line: 0,
            max_new_line: 0,
        };
        assert_eq!(display_file_path(&file, true), "README.md → testing.md");
    }

    #[test]
    fn reaction_summary_spans_formats_ordered_reactions() {
        let mut reactions = HashMap::new();
        reactions.insert("heart".to_string(), 1);
        reactions.insert("+1".to_string(), 2);
        reactions.insert("eyes".to_string(), 3);

        let spans = reaction_summary_spans(&reactions).unwrap();
        let text: String = spans.iter().map(|span| span.content.as_ref()).collect();

        assert!(text.contains("\u{1f44d}2"));
        assert!(text.contains("\u{2764}\u{fe0f}1"));
        assert!(text.contains("\u{1f440}3"));
        assert!(text.find('\u{1f44d}').unwrap() < text.find('\u{2764}').unwrap());
        assert!(text.find('\u{2764}').unwrap() < text.find('\u{1f440}').unwrap());
    }

    #[test]
    fn diff_context_bar_prioritizes_commit_then_trail_then_relations() {
        let files = vec![
            DiffFile::from_status("src/core.rs", "modified"),
            DiffFile::from_status("src/handler.rs", "modified"),
            DiffFile::from_status("src/handler_test.rs", "modified"),
        ];
        let relations = crate::review_overview::FileRelations {
            depends_on: vec![0],
            used_by: vec![],
            moved_with: vec![],
            counterpart: Some(2),
        };

        let commit_line = diff_context_bar_line(
            Some(DiffCommitContext {
                index: 1,
                total: 3,
                short_sha: "abc1234",
                headline: "refactor auth flow",
            }),
            &[0, 1],
            Some("if ready › match event"),
            &relations,
            &files,
            false,
            80,
        )
        .unwrap();
        let commit_text: String = commit_line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(commit_text.contains("commit 2/3 abc1234"));
        assert!(commit_text.contains("refactor auth flow"));
        assert!(commit_text.contains("g</g> step"));

        let trail_line = diff_context_bar_line(
            None,
            &[0, 1],
            Some("if ready"),
            &relations,
            &files,
            false,
            80,
        )
        .unwrap();
        let trail_text: String = trail_line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(trail_text.contains("trail:"));
        assert!(trail_text.contains("core.rs → handler.rs"));
        assert!(trail_text.contains("Ctrl-o back"));

        let ctrl_line = diff_context_bar_line(
            None,
            &[],
            Some("if ready › match event"),
            &relations,
            &files,
            false,
            80,
        )
        .unwrap();
        let ctrl_text: String = ctrl_line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(ctrl_text.contains("in: if ready › match event"));
        assert!(ctrl_text.contains("test: handler_test.rs (T)"));

        let rel_line =
            diff_context_bar_line(None, &[], None, &relations, &files, false, 80).unwrap();
        let rel_text: String = rel_line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(rel_text.contains("uses: core.rs"));
        assert!(rel_text.contains("test: handler_test.rs (T)"));

        let empty = diff_context_bar_line(
            None,
            &[],
            None,
            &crate::review_overview::FileRelations::default(),
            &files,
            false,
            80,
        );
        assert!(empty.is_none());
    }

    #[test]
    fn clip_line_horizontal_marks_right_and_left_overflow() {
        let line = Line::from(Span::raw("0123456789abcdef"));

        let (fits, overflow) = clip_line_horizontal(line.clone(), 0, 20);
        assert!(!overflow);
        let fits_text: String = fits.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(fits_text, "0123456789abcdef");

        let (clipped, overflow) = clip_line_horizontal(line.clone(), 0, 10);
        assert!(overflow);
        let clipped_text: String = clipped.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(clipped_text, "012345678▸");

        let (scrolled, overflow) = clip_line_horizontal(line, 4, 10);
        assert!(overflow);
        let scrolled_text: String = scrolled.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(scrolled_text, "◂56789abc▸");
    }

    #[test]
    fn hunk_header_line_includes_hidden_gap_count_when_space_allows() {
        let line = hunk_header_line_with_badge_and_gap(
            "@@ -40,3 +40,3 @@ fn work()",
            60,
            None,
            None,
            Some(17),
        );
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("fn work()"), "got: {text}");
        assert!(text.contains("⋯ 17 lines"), "got: {text}");
    }

    #[test]
    fn hunk_header_line_truncates_long_func_to_fit_width_and_keep_gap() {
        let line = hunk_header_line_with_badge_and_gap(
            "@@ -40,3 +40,3 @@ fn very_long_function_name_that_exceeds_narrow_panel()",
            40,
            None,
            None,
            Some(17),
        );
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            line_display_width(&line) <= 40,
            "width exceeded 40: {} ({text:?})",
            line_display_width(&line)
        );
        assert!(
            text.contains("⋯ 17 lines"),
            "gap label should remain visible when func is truncated: {text:?}"
        );
    }

    #[test]
    fn clip_line_horizontal_handles_wide_chars_and_scrolled_past_end() {
        // Wide chars at odd offset should split cleanly without exceeding max_width.
        let wide = Line::from(Span::raw("あいうえお"));
        let (scrolled, overflow) = clip_line_horizontal(wide.clone(), 1, 6);
        assert!(overflow);
        assert_eq!(line_display_width(&scrolled), 6);
        let text: String = scrolled.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.starts_with('◂') && text.ends_with('▸'), "got {text:?}");

        // Scrolling completely past a short line should not leave an orphan left arrow.
        let short = Line::from(Span::raw("abc"));
        let (past, overflow) = clip_line_horizontal(short, 10, 20);
        assert!(!overflow);
        let past_text: String = past.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(past_text, "");

        // Right clip marker should not inherit emphasis bg from an offscreen trailing span.
        let base_bg = Color::Rgb(22, 42, 34);
        let emph_bg = Color::Rgb(34, 86, 50);
        let styled = Line::from(vec![
            Span::styled("0123456789", Style::default().bg(base_bg)),
            Span::styled("OFFSCREEN", Style::default().bg(emph_bg)),
        ]);
        let (clipped, overflow) = clip_line_horizontal(styled, 0, 8);
        assert!(overflow);
        assert_eq!(clipped.spans.last().unwrap().style.bg, Some(base_bg));
    }
}
