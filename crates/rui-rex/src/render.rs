use std::sync::OnceLock;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use rui_core::pipeline::word_diff::compute_emphasis_ranges;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Style, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use unicode_width::UnicodeWidthStr;

use crate::protocol::{StyledLine, StyledSpan};

const WORD_DIFF_ADDED_BG: &str = "#2b543b";
const WORD_DIFF_REMOVED_BG: &str = "#5c2838";
const INLINE_CODE_FG: &str = "#7dcfff";
const INLINE_CODE_BG: &str = "#292e42";
const HEADING_H1_FG: &str = "#7dcfff";
const HEADING_H2_FG: &str = "#7aa2f7";
const HEADING_H3_FG: &str = "#bb9af7";
const HEADING_OTHER_FG: &str = "#e0af68";
const LINK_FG: &str = "#7aa2f7";
const QUOTE_BAR_FG: &str = "#7aa2f7";
const QUOTE_TEXT_FG: &str = "#a9b1d6";
const BORDER_FG: &str = "#414868";
const DIM_FG: &str = "#565f89";
const GREEN_FG: &str = "#9ece6a";
const TEXT_FG: &str = "#c0caf5";

struct HighlightAssets {
    syntax_set: SyntaxSet,
    theme: Theme,
}

static ASSETS: OnceLock<HighlightAssets> = OnceLock::new();

fn assets() -> &'static HighlightAssets {
    ASSETS.get_or_init(|| {
        let syntax_set = SyntaxSet::load_defaults_newlines();
        let theme_set = ThemeSet::load_defaults();
        let theme = theme_set
            .themes
            .get("base16-ocean.dark")
            .or_else(|| theme_set.themes.values().next())
            .cloned()
            .expect("syntect bundled themes must not be empty");
        HighlightAssets { syntax_set, theme }
    })
}

fn push_span(line: &mut StyledLine, span: StyledSpan) {
    if span.t.is_empty() {
        return;
    }
    if let Some(last) = line.last_mut()
        && last.same_style(&span)
    {
        last.t.push_str(&span.t);
        return;
    }
    line.push(span);
}

fn rgb_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn syntax_for_path<'a>(syntax_set: &'a SyntaxSet, path: &str) -> Option<&'a SyntaxReference> {
    if let Some(syn) = syntax_set.find_syntax_for_file(path).ok().flatten() {
        return Some(syn);
    }
    let ext = path.rsplit('.').next()?;
    let lower = ext.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "ts" | "tsx" | "mts" | "cts" | "jsx" | "mjs" | "cjs" => "js",
        "toml" => "ini",
        "lua" => "lua",
        "mdx" => "md",
        other => other,
    };
    syntax_set.find_syntax_by_extension(mapped)
}

fn syntax_for_lang<'a>(syntax_set: &'a SyntaxSet, lang: &str) -> Option<&'a SyntaxReference> {
    if lang.is_empty() {
        return None;
    }
    let lower = lang.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "ts" | "tsx" | "typescript" | "jsx" | "javascript" => "js",
        "rs" => "rust",
        "sh" | "zsh" => "bash",
        "toml" => "ini",
        "md" | "mdx" => "md",
        other => other,
    };
    syntax_set
        .find_syntax_by_token(mapped)
        .or_else(|| syntax_set.find_syntax_by_extension(mapped))
}

pub struct FileHighlighter {
    highlighter: Option<HighlightLines<'static>>,
}

impl FileHighlighter {
    pub fn for_path(path: &str) -> Self {
        let assets = assets();
        let highlighter = syntax_for_path(&assets.syntax_set, path)
            .map(|s| HighlightLines::new(s, &assets.theme));
        Self { highlighter }
    }

    pub fn highlight_spans(
        &mut self,
        content: &str,
        paired_content: Option<&str>,
        is_added: Option<bool>,
    ) -> Vec<StyledSpan> {
        let emphasis = match (paired_content, is_added) {
            (Some(paired), Some(added)) => compute_emphasis_ranges(content, paired, added),
            _ => Vec::new(),
        };
        let emp_bg = match is_added {
            Some(true) => Some(WORD_DIFF_ADDED_BG),
            Some(false) => Some(WORD_DIFF_REMOVED_BG),
            None => None,
        };

        let Some(hl) = self.highlighter.as_mut() else {
            return plain_spans_with_emphasis(content, &emphasis, emp_bg);
        };

        let assets = assets();
        let Ok(regions) = hl.highlight_line(content, &assets.syntax_set) else {
            return plain_spans_with_emphasis(content, &emphasis, emp_bg);
        };

        regions_with_emphasis(&regions, &emphasis, emp_bg)
    }
}

fn plain_spans_with_emphasis(
    content: &str,
    emphasis: &[(usize, usize)],
    emp_bg: Option<&str>,
) -> Vec<StyledSpan> {
    if emphasis.is_empty() {
        return vec![StyledSpan::plain(content)];
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    for &(start, end) in emphasis {
        let start = start.min(content.len());
        let end = end.min(content.len());
        if start > pos && content.is_char_boundary(pos) && content.is_char_boundary(start) {
            push_span(&mut out, StyledSpan::plain(&content[pos..start]));
        }
        if end > start && content.is_char_boundary(start) && content.is_char_boundary(end) {
            push_span(
                &mut out,
                StyledSpan {
                    t: content[start..end].to_string(),
                    fg: None,
                    bg: emp_bg.map(str::to_string),
                    b: true,
                    i: false,
                    d: false,
                    u: false,
                },
            );
        }
        pos = pos.max(end);
    }
    if pos < content.len() && content.is_char_boundary(pos) {
        push_span(&mut out, StyledSpan::plain(&content[pos..]));
    }
    out
}

fn regions_with_emphasis(
    regions: &[(Style, &str)],
    emphasis: &[(usize, usize)],
    emp_bg: Option<&str>,
) -> Vec<StyledSpan> {
    let mut out = Vec::new();
    let mut offset = 0usize;

    for &(style, text) in regions {
        let seg_start = offset;
        let seg_end = offset + text.len();
        offset = seg_end;

        let fg = Some(rgb_hex(
            style.foreground.r,
            style.foreground.g,
            style.foreground.b,
        ));
        let bold = style.font_style.contains(FontStyle::BOLD);
        let italic = style.font_style.contains(FontStyle::ITALIC);
        let underline = style.font_style.contains(FontStyle::UNDERLINE);

        if emphasis.is_empty() {
            push_span(
                &mut out,
                StyledSpan {
                    t: text.to_string(),
                    fg,
                    bg: None,
                    b: bold,
                    i: italic,
                    d: false,
                    u: underline,
                },
            );
            continue;
        }

        let mut local_pos = 0usize;
        for &(emp_start, emp_end) in emphasis {
            if emp_end <= seg_start || emp_start >= seg_end {
                continue;
            }
            let rel_start = emp_start.saturating_sub(seg_start).min(text.len());
            let rel_end = emp_end.saturating_sub(seg_start).min(text.len());
            if rel_start > local_pos
                && text.is_char_boundary(local_pos)
                && text.is_char_boundary(rel_start)
            {
                push_span(
                    &mut out,
                    StyledSpan {
                        t: text[local_pos..rel_start].to_string(),
                        fg: fg.clone(),
                        bg: None,
                        b: bold,
                        i: italic,
                        d: false,
                        u: underline,
                    },
                );
            }
            if rel_end > rel_start
                && text.is_char_boundary(rel_start)
                && text.is_char_boundary(rel_end)
            {
                push_span(
                    &mut out,
                    StyledSpan {
                        t: text[rel_start..rel_end].to_string(),
                        fg: fg.clone(),
                        bg: emp_bg.map(str::to_string),
                        b: true,
                        i: italic,
                        d: false,
                        u: underline,
                    },
                );
            }
            local_pos = local_pos.max(rel_end);
        }
        if local_pos < text.len() && text.is_char_boundary(local_pos) {
            push_span(
                &mut out,
                StyledSpan {
                    t: text[local_pos..].to_string(),
                    fg,
                    bg: None,
                    b: bold,
                    i: italic,
                    d: false,
                    u: underline,
                },
            );
        }
    }

    out
}

fn highlight_code_lines(lang: &str, code: &str) -> Vec<StyledLine> {
    let assets = assets();
    let syntax = syntax_for_lang(&assets.syntax_set, lang);
    let mut hl = syntax.map(|s| HighlightLines::new(s, &assets.theme));
    let mut out = Vec::new();
    for raw_line in code.lines() {
        let mut line = Vec::new();
        if let Some(hl) = hl.as_mut()
            && let Ok(regions) = hl.highlight_line(raw_line, &assets.syntax_set)
        {
            for (style, text) in regions {
                push_span(
                    &mut line,
                    StyledSpan {
                        t: text.to_string(),
                        fg: Some(rgb_hex(
                            style.foreground.r,
                            style.foreground.g,
                            style.foreground.b,
                        )),
                        bg: None,
                        b: style.font_style.contains(FontStyle::BOLD),
                        i: style.font_style.contains(FontStyle::ITALIC),
                        d: false,
                        u: style.font_style.contains(FontStyle::UNDERLINE),
                    },
                );
            }
        } else {
            push_span(&mut line, StyledSpan::fg(raw_line, TEXT_FG));
        }
        out.push(line);
    }
    if out.is_empty() {
        out.push(Vec::new());
    }
    out
}

#[derive(Clone, Default)]
struct InlineState {
    bold: bool,
    italic: bool,
    strike: bool,
    link_url: Option<String>,
    heading: Option<HeadingLevel>,
    quote_depth: usize,
}

impl InlineState {
    fn span(&self, text: &str) -> StyledSpan {
        if let Some(level) = self.heading {
            let fg = match level {
                HeadingLevel::H1 => HEADING_H1_FG,
                HeadingLevel::H2 => HEADING_H2_FG,
                HeadingLevel::H3 => HEADING_H3_FG,
                _ => HEADING_OTHER_FG,
            };
            return StyledSpan {
                t: text.to_string(),
                fg: Some(fg.to_string()),
                bg: None,
                b: true,
                i: self.italic,
                d: false,
                u: self.link_url.is_some(),
            };
        }
        if self.link_url.is_some() {
            return StyledSpan {
                t: text.to_string(),
                fg: Some(LINK_FG.to_string()),
                bg: None,
                b: self.bold,
                i: self.italic,
                d: false,
                u: true,
            };
        }
        if self.strike {
            return StyledSpan {
                t: text.to_string(),
                fg: Some(DIM_FG.to_string()),
                bg: None,
                b: false,
                i: true,
                d: true,
                u: false,
            };
        }
        if self.quote_depth > 0 {
            return StyledSpan {
                t: text.to_string(),
                fg: Some(QUOTE_TEXT_FG.to_string()),
                bg: None,
                b: self.bold,
                i: true,
                d: false,
                u: false,
            };
        }
        StyledSpan {
            t: text.to_string(),
            fg: Some(TEXT_FG.to_string()),
            bg: None,
            b: self.bold,
            i: self.italic,
            d: false,
            u: false,
        }
    }
}

/// Render GitHub-flavored Markdown into rich `rex.tui`-compatible styled lines.
pub fn render_markdown_lines(markdown: &str) -> Vec<StyledLine> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_FOOTNOTES);

    let parser = Parser::new_ext(markdown, options);
    let mut lines: Vec<StyledLine> = Vec::new();
    let mut current: StyledLine = Vec::new();
    let mut inline = InlineState::default();
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut item_pending_prefix = false;

    let mut code_block: Option<(String, String)> = None;
    let mut in_image: Option<(String, String)> = None;
    let mut table_rows: Option<Vec<(bool, Vec<String>)>> = None;
    let mut current_table_row: Option<(bool, Vec<String>)> = None;
    let mut current_table_cell = String::new();
    let mut in_table_head = false;

    let flush_line = |lines: &mut Vec<StyledLine>, current: &mut StyledLine| {
        if !current.is_empty() {
            lines.push(std::mem::take(current));
        }
    };

    let push_quote_prefix = |current: &mut StyledLine, quote_depth: usize| {
        if current.is_empty() && quote_depth > 0 {
            for _ in 0..quote_depth {
                push_span(current, StyledSpan::fg("▎ ", QUOTE_BAR_FG));
            }
        }
    };

    for event in parser {
        if let Some((lang, buf)) = code_block.as_mut() {
            match event {
                Event::Text(t) | Event::Code(t) => buf.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let header_label = if lang.is_empty() {
                        "╭────────────────────────".to_string()
                    } else {
                        format!("╭─ {lang} ────────────────")
                    };
                    let mut top = Vec::new();
                    push_quote_prefix(&mut top, inline.quote_depth);
                    push_span(&mut top, StyledSpan::fg(header_label, BORDER_FG));
                    lines.push(top);

                    for hl_line in highlight_code_lines(lang, buf) {
                        let mut row = Vec::new();
                        push_quote_prefix(&mut row, inline.quote_depth);
                        push_span(&mut row, StyledSpan::fg("│ ", BORDER_FG));
                        for sp in hl_line {
                            push_span(&mut row, sp);
                        }
                        lines.push(row);
                    }

                    let mut bottom = Vec::new();
                    push_quote_prefix(&mut bottom, inline.quote_depth);
                    push_span(
                        &mut bottom,
                        StyledSpan::fg("╰────────────────────────", BORDER_FG),
                    );
                    lines.push(bottom);
                    lines.push(Vec::new());
                    code_block = None;
                }
                _ => {}
            }
            continue;
        }

        if let Some((src, alt)) = in_image.as_mut() {
            match event {
                Event::Text(t) | Event::Code(t) => alt.push_str(&t),
                Event::End(TagEnd::Image) => {
                    push_quote_prefix(&mut current, inline.quote_depth);
                    let label = if alt.is_empty() {
                        format!("[img: {src}]")
                    } else {
                        format!("[img: {alt} ({src})]")
                    };
                    push_span(
                        &mut current,
                        StyledSpan {
                            t: label,
                            fg: Some(HEADING_H3_FG.to_string()),
                            bg: Some(INLINE_CODE_BG.to_string()),
                            b: false,
                            i: true,
                            d: false,
                            u: false,
                        },
                    );
                    in_image = None;
                }
                _ => {}
            }
            continue;
        }

        if table_rows.is_some() {
            match event {
                Event::Start(Tag::TableHead) => {
                    in_table_head = true;
                    current_table_row = Some((true, Vec::new()));
                }
                Event::End(TagEnd::TableHead) => {
                    if let Some(row) = current_table_row.take()
                        && let Some(rows) = table_rows.as_mut()
                    {
                        rows.push(row);
                    }
                    in_table_head = false;
                }
                Event::Start(Tag::TableRow) => {
                    current_table_row = Some((in_table_head, Vec::new()));
                }
                Event::End(TagEnd::TableRow) => {
                    if let Some(row) = current_table_row.take()
                        && let Some(rows) = table_rows.as_mut()
                    {
                        rows.push(row);
                    }
                }
                Event::Start(Tag::TableCell) => {
                    current_table_cell.clear();
                }
                Event::End(TagEnd::TableCell) => {
                    if let Some((_, cells)) = current_table_row.as_mut() {
                        cells.push(std::mem::take(&mut current_table_cell).trim().to_string());
                    }
                }
                Event::Text(t) | Event::Code(t) => current_table_cell.push_str(&t),
                Event::End(TagEnd::Table) => {
                    if let Some(rows) = table_rows.take() {
                        render_table_box(&rows, inline.quote_depth, &mut lines);
                        lines.push(Vec::new());
                    }
                }
                _ => {}
            }
            continue;
        }

        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    flush_line(&mut lines, &mut current);
                    inline.heading = Some(level);
                    let prefix = match level {
                        HeadingLevel::H1 => "▌ ",
                        HeadingLevel::H2 => "## ",
                        HeadingLevel::H3 => "### ",
                        _ => "#### ",
                    };
                    push_quote_prefix(&mut current, inline.quote_depth);
                    push_span(&mut current, inline.span(prefix));
                }
                Tag::Paragraph => {}
                Tag::BlockQuote(_) => {
                    flush_line(&mut lines, &mut current);
                    inline.quote_depth += 1;
                }
                Tag::CodeBlock(kind) => {
                    flush_line(&mut lines, &mut current);
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next().unwrap_or("").to_string()
                        }
                        CodeBlockKind::Indented => String::new(),
                    };
                    code_block = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    flush_line(&mut lines, &mut current);
                    list_stack.push(start);
                }
                Tag::Item => {
                    flush_line(&mut lines, &mut current);
                    item_pending_prefix = true;
                }
                Tag::Table(_) => {
                    flush_line(&mut lines, &mut current);
                    table_rows = Some(Vec::new());
                }
                Tag::Emphasis => inline.italic = true,
                Tag::Strong => inline.bold = true,
                Tag::Strikethrough => inline.strike = true,
                Tag::Link { dest_url, .. } => inline.link_url = Some(dest_url.to_string()),
                Tag::Image { dest_url, .. } => {
                    in_image = Some((dest_url.to_string(), String::new()));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(level) => {
                    let heading_width: usize = current
                        .iter()
                        .map(|s| UnicodeWidthStr::width(s.t.as_str()))
                        .sum();
                    flush_line(&mut lines, &mut current);
                    inline.heading = None;
                    if matches!(level, HeadingLevel::H1 | HeadingLevel::H2) {
                        let ch = if level == HeadingLevel::H1 {
                            "━"
                        } else {
                            "─"
                        };
                        let fg = if level == HeadingLevel::H1 {
                            HEADING_H1_FG
                        } else {
                            BORDER_FG
                        };
                        let rule = ch.repeat(heading_width.clamp(12, 64));
                        lines.push(vec![StyledSpan::fg(rule, fg)]);
                    }
                    lines.push(Vec::new());
                }
                TagEnd::Paragraph => {
                    flush_line(&mut lines, &mut current);
                    if list_stack.is_empty() {
                        lines.push(Vec::new());
                    }
                }
                TagEnd::BlockQuote(_) => {
                    flush_line(&mut lines, &mut current);
                    inline.quote_depth = inline.quote_depth.saturating_sub(1);
                    if inline.quote_depth == 0 {
                        lines.push(Vec::new());
                    }
                }
                TagEnd::List(_) => {
                    flush_line(&mut lines, &mut current);
                    list_stack.pop();
                    if list_stack.is_empty() {
                        lines.push(Vec::new());
                    }
                }
                TagEnd::Item => {
                    flush_line(&mut lines, &mut current);
                    item_pending_prefix = false;
                }
                TagEnd::Emphasis => inline.italic = false,
                TagEnd::Strong => inline.bold = false,
                TagEnd::Strikethrough => inline.strike = false,
                TagEnd::Link => {
                    if let Some(url) = inline.link_url.take()
                        && !url.is_empty()
                    {
                        push_span(
                            &mut current,
                            StyledSpan {
                                t: format!(" ({url})"),
                                fg: Some(DIM_FG.to_string()),
                                bg: None,
                                b: false,
                                i: false,
                                d: true,
                                u: false,
                            },
                        );
                    }
                }
                _ => {}
            },
            Event::TaskListMarker(checked) => {
                let indent = "  ".repeat(list_stack.len().saturating_sub(1));
                push_quote_prefix(&mut current, inline.quote_depth);
                if !indent.is_empty() {
                    push_span(&mut current, StyledSpan::plain(indent));
                }
                if checked {
                    push_span(&mut current, StyledSpan::fg("☑ ", GREEN_FG));
                } else {
                    push_span(&mut current, StyledSpan::fg("☐ ", DIM_FG));
                }
                item_pending_prefix = false;
            }
            Event::Text(text) => {
                if item_pending_prefix {
                    push_list_bullet(&mut current, &mut list_stack, inline.quote_depth);
                    item_pending_prefix = false;
                }
                for (idx, part) in text.split('\n').enumerate() {
                    if idx > 0 {
                        flush_line(&mut lines, &mut current);
                    }
                    push_quote_prefix(&mut current, inline.quote_depth);
                    push_span(&mut current, inline.span(part));
                }
            }
            Event::Code(code) => {
                if item_pending_prefix {
                    push_list_bullet(&mut current, &mut list_stack, inline.quote_depth);
                    item_pending_prefix = false;
                }
                push_quote_prefix(&mut current, inline.quote_depth);
                push_span(
                    &mut current,
                    StyledSpan {
                        t: format!(" {code} "),
                        fg: Some(INLINE_CODE_FG.to_string()),
                        bg: Some(INLINE_CODE_BG.to_string()),
                        b: false,
                        i: false,
                        d: false,
                        u: false,
                    },
                );
            }
            Event::SoftBreak | Event::HardBreak => {
                flush_line(&mut lines, &mut current);
            }
            Event::Rule => {
                flush_line(&mut lines, &mut current);
                lines.push(vec![StyledSpan::fg("─".repeat(48), BORDER_FG)]);
                lines.push(Vec::new());
            }
            _ => {}
        }
    }

    flush_line(&mut lines, &mut current);
    while lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    lines
}

fn push_list_bullet(current: &mut StyledLine, list_stack: &mut [Option<u64>], quote_depth: usize) {
    if current.is_empty() && quote_depth > 0 {
        for _ in 0..quote_depth {
            push_span(current, StyledSpan::fg("▎ ", QUOTE_BAR_FG));
        }
    }
    let indent = "  ".repeat(list_stack.len().saturating_sub(1));
    if !indent.is_empty() {
        push_span(current, StyledSpan::plain(indent));
    }
    if let Some(counter) = list_stack.last_mut() {
        match counter {
            Some(n) => {
                push_span(current, StyledSpan::fg(format!("{n}. "), HEADING_H2_FG));
                *n += 1;
            }
            None => push_span(current, StyledSpan::fg("• ", HEADING_H2_FG)),
        }
    }
}

fn pad_cell(text: &str, width: usize) -> String {
    let w = UnicodeWidthStr::width(text);
    if w >= width {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width - w))
    }
}

fn render_table_box(rows: &[(bool, Vec<String>)], quote_depth: usize, out: &mut Vec<StyledLine>) {
    let col_count = rows.iter().map(|(_, cells)| cells.len()).max().unwrap_or(0);
    if col_count == 0 {
        return;
    }
    let mut widths = vec![1usize; col_count];
    for (_, cells) in rows {
        for (i, cell) in cells.iter().enumerate() {
            widths[i] = widths[i].max(UnicodeWidthStr::width(cell.as_str()));
        }
    }

    let make_border = |left: &str, mid: &str, right: &str| -> StyledLine {
        let mut line = Vec::new();
        for _ in 0..quote_depth {
            push_span(&mut line, StyledSpan::fg("▎ ", QUOTE_BAR_FG));
        }
        let mut s = String::from(left);
        for (i, &w) in widths.iter().enumerate() {
            if i > 0 {
                s.push_str(mid);
            }
            s.push_str(&"─".repeat(w + 2));
        }
        s.push_str(right);
        push_span(&mut line, StyledSpan::fg(s, BORDER_FG));
        line
    };

    out.push(make_border("┌", "┬", "┐"));
    for (idx, (is_head, cells)) in rows.iter().enumerate() {
        let mut line = Vec::new();
        for _ in 0..quote_depth {
            push_span(&mut line, StyledSpan::fg("▎ ", QUOTE_BAR_FG));
        }
        push_span(&mut line, StyledSpan::fg("│", BORDER_FG));
        for (i, &w) in widths.iter().enumerate() {
            let text = cells.get(i).map(String::as_str).unwrap_or("");
            let padded = format!(" {} ", pad_cell(text, w));
            if *is_head {
                push_span(
                    &mut line,
                    StyledSpan {
                        t: padded,
                        fg: Some(HEADING_H1_FG.to_string()),
                        bg: None,
                        b: true,
                        i: false,
                        d: false,
                        u: false,
                    },
                );
            } else {
                push_span(&mut line, StyledSpan::fg(padded, TEXT_FG));
            }
            push_span(&mut line, StyledSpan::fg("│", BORDER_FG));
        }
        out.push(line);
        if *is_head && idx + 1 < rows.len() {
            out.push(make_border("├", "┼", "┤"));
        }
    }
    out.push(make_border("└", "┴", "┘"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_spans_applies_syntax_colors_and_word_diff_background() {
        let mut hl = FileHighlighter::for_path("src/lib.rs");
        let spans = hl.highlight_spans(
            "pub fn greet(name: &str) -> String {",
            Some("pub fn hello(name: &str) -> String {"),
            Some(true),
        );
        assert!(spans.iter().any(|s| s.fg.is_some()));
        let emphasized = spans
            .iter()
            .find(|s| s.bg.as_deref() == Some(WORD_DIFF_ADDED_BG))
            .expect("expected word-diff emphasized span");
        assert!(emphasized.t.contains("greet"));
        assert!(emphasized.b);
    }

    #[test]
    fn render_markdown_lines_renders_headings_tasks_tables_quotes_and_code() {
        let md = "\
# Overview

> Quoted insight

- [x] Done task
- [ ] Open task

| Name | Status |
| --- | --- |
| rui | ready |

```rust
fn main() {}
```
";
        let lines = render_markdown_lines(md);
        let plain: Vec<String> = lines
            .iter()
            .map(|l| l.iter().map(|s| s.t.as_str()).collect::<String>())
            .collect();
        let joined = plain.join("\n");

        assert!(joined.contains("▌ Overview"));
        assert!(joined.contains("━━━"));
        assert!(joined.contains("▎ Quoted insight"));
        assert!(joined.contains("☑ Done task"));
        assert!(joined.contains("☐ Open task"));
        assert!(joined.contains("┌──────┬────────┐"));
        assert!(joined.contains("│ rui  │ ready  │"));
        assert!(joined.contains("╭─ rust "));
        assert!(joined.contains("fn main() {}"));
    }
}
