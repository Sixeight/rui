use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use super::super::helpers::wrap_line;
use super::super::markdown::{
    ContentBlock, MARKDOWN_WRAP_WIDTH, cached_markdown_to_content_blocks,
};
use super::super::syntax::fg_markdown_body;

const LAZY_RENDER_MARGIN: usize = 24;

pub(super) fn should_render_markdown_block(
    markdown_lazy_render: bool,
    block_start: usize,
    block_lines: usize,
    scroll: usize,
    visible_height: usize,
) -> bool {
    if !markdown_lazy_render {
        return true;
    }
    let block_lines = block_lines.max(1);
    let block_end = block_start.saturating_add(block_lines.saturating_sub(1));
    let visible_start = scroll.saturating_sub(LAZY_RENDER_MARGIN);
    let visible_end = scroll
        .saturating_add(visible_height)
        .saturating_add(LAZY_RENDER_MARGIN);
    block_start <= visible_end && block_end >= visible_start
}

pub(super) fn markdown_block_starts_before_viewport_end(
    block_start: usize,
    scroll: usize,
    visible_height: usize,
) -> bool {
    let visible_end = scroll
        .saturating_add(visible_height)
        .saturating_add(LAZY_RENDER_MARGIN);
    block_start <= visible_end
}

pub(super) fn markdown_may_exceed_line_estimate(text: &str) -> bool {
    text.contains("![")
        || text.contains('|')
        || contains_ascii_ignore_case(text, "<img")
        || contains_ascii_ignore_case(text, "<table")
        || contains_ascii_ignore_case(text, "<video")
        || text.contains("/blob/")
}

fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

pub(super) fn description_markdown_width(viewport_width: usize, prefix_width: usize) -> usize {
    viewport_width.min(MARKDOWN_WRAP_WIDTH.saturating_add(prefix_width))
}

pub(super) fn description_source_lines(text: &str, width: usize) -> Vec<Line<'static>> {
    text.lines()
        .flat_map(|line| {
            wrap_line(
                Line::from(Span::styled(
                    line.to_owned(),
                    Style::default().fg(fg_markdown_body()),
                )),
                width,
            )
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) enum ConversationMarkdownWidth {
    Description(usize),
    Available(usize),
}

impl ConversationMarkdownWidth {
    pub(super) fn max_width(self, prefix_width: usize) -> usize {
        match self {
            Self::Description(viewport_width) => {
                description_markdown_width(viewport_width, prefix_width)
            }
            Self::Available(max_width) => max_width,
        }
    }
}

pub(super) fn conversation_markdown_content_width(max_width: usize, prefix_width: usize) -> usize {
    max_width.saturating_sub(prefix_width).max(1)
}

pub(super) fn conversation_markdown_blocks(
    text: &str,
    foreground: Color,
    background: Option<Color>,
    comments_version: usize,
    syntax_context: Option<(&syntect::parsing::SyntaxSet, &syntect::highlighting::Theme)>,
    width: ConversationMarkdownWidth,
    prefix_width: usize,
) -> Vec<ContentBlock> {
    let max_width = width.max_width(prefix_width);
    let content_width = conversation_markdown_content_width(max_width, prefix_width);
    let mermaid_width = u16::try_from(content_width).unwrap_or(u16::MAX);
    super::super::markdown::with_mermaid_width(mermaid_width, || {
        cached_markdown_to_content_blocks(
            text,
            foreground,
            background,
            comments_version,
            syntax_context,
        )
    })
}
