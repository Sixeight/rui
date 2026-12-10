//! Format GitHub Actions job logs closer to the web UI, including collapsible groups.

use std::borrow::Cow;
use std::collections::HashSet;

use ansi_to_tui::IntoText;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use rui_core::terminal_text::strip_control_chars;

use super::helpers::wrap_line;
use super::syntax::cursor_bg;
use crate::ui::popup::dim_style;

const TIME_WIDTH: usize = 8; // HH:MM:SS
const TIME_GAP: &str = "  ";
const NEST_INDENT: &str = "  ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CiLogKind {
    Normal,
    Group,
    EndGroup,
    Error,
    Warning,
    Notice,
    Debug,
    Command,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedCiLogLine {
    time: Option<String>,
    kind: CiLogKind,
    /// Message body; may still contain ANSI escape sequences.
    message: String,
}

#[derive(Debug, Clone)]
enum CiLogNode {
    Line(ParsedCiLogLine),
    Group {
        id: u32,
        header: ParsedCiLogLine,
        children: Vec<CiLogNode>,
        /// True when this group or a descendant contains Error
        /// (GitHub auto-expands failed steps; warnings alone stay collapsed).
        interesting: bool,
    },
}

/// How group expand/collapse is decided.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum CiLogFoldState {
    /// Collapse all groups except those that contain errors (and their ancestors).
    /// Matches GitHub's "failed steps auto-expand" heuristic on raw logs.
    #[default]
    Smart,
    /// Explicitly expanded group ids.
    Manual(HashSet<u32>),
}

/// Per displayed line, used for fold toggles from the viewport.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CiLogLineMeta {
    /// Set when this display line is a group header.
    pub group_header: Option<u32>,
    /// Innermost group that contains this line (header uses its own id).
    pub enclosing_group: Option<u32>,
    /// Error/Warning lines (for `[` / `]` navigation).
    pub is_issue: bool,
}

/// Result of rendering a CI log body.
#[derive(Debug, Clone, Default)]
pub(crate) struct CiLogRender {
    pub lines: Vec<Line<'static>>,
    pub meta: Vec<CiLogLineMeta>,
    pub all_group_ids: HashSet<u32>,
    pub smart_expanded: HashSet<u32>,
    /// Indexes within the appended log lines (not full detail) that are issues.
    pub issue_line_indexes: Vec<usize>,
}

/// Cached full render for a single check-run log at a given fold/width.
#[derive(Debug, Clone)]
pub(crate) struct CiLogRenderCache {
    pub details_url: String,
    pub width: usize,
    pub fold: CiLogFoldState,
    pub render: CiLogRender,
}

/// Parsed CI log ready for repeated fold/render passes without re-parsing.
#[derive(Debug, Clone)]
pub(crate) struct CiLogDocument {
    nodes: Vec<CiLogNode>,
    pub smart_expanded: HashSet<u32>,
    pub all_group_ids: HashSet<u32>,
}

pub(crate) fn parse_ci_log_document(body: &str) -> CiLogDocument {
    let prepared = prepare_ci_log_body(body);
    let nodes = build_ci_log_tree(&prepared);
    let smart_expanded = smart_expanded_groups(&nodes);
    let all_group_ids = collect_group_ids(&nodes);
    CiLogDocument {
        nodes,
        smart_expanded,
        all_group_ids,
    }
}

pub(crate) fn render_ci_log_document_owned(
    doc: &CiLogDocument,
    width: usize,
    prefix: &Span<'static>,
    fold: &CiLogFoldState,
    focus_group: Option<u32>,
) -> CiLogRender {
    let content_width = width.saturating_sub(prefix.content.chars().count());
    let mut render = CiLogRender {
        lines: Vec::new(),
        meta: Vec::new(),
        all_group_ids: doc.all_group_ids.clone(),
        smart_expanded: doc.smart_expanded.clone(),
        issue_line_indexes: Vec::new(),
    };
    render_nodes(
        &doc.nodes,
        fold,
        &doc.smart_expanded,
        content_width,
        prefix,
        None,
        0,
        focus_group,
        &mut render,
    );

    render.issue_line_indexes = render
        .meta
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.is_issue.then_some(i))
        .collect();
    render
}

/// Append formatted CI log lines (GitHub Actions UI style) into `out_lines`,
/// returning fold metadata aligned with the appended lines.
#[cfg(test)]
pub(super) fn append_ci_log_lines(
    out_lines: &mut Vec<Line<'static>>,
    body: &str,
    width: usize,
    prefix: &Span<'static>,
    fold: &CiLogFoldState,
    focus_group: Option<u32>,
) -> CiLogRender {
    let doc = parse_ci_log_document(body);
    let render = render_ci_log_document_owned(&doc, width, prefix, fold, focus_group);
    out_lines.extend(render.lines.iter().cloned());
    render
}

fn prepare_ci_log_body(body: &str) -> String {
    let decoded = decode_caret_encoded_esc(body);
    let normalized = normalize_st_terminated_osc(decoded.as_ref());
    strip_bom(normalized.as_ref()).into_owned()
}

fn smart_expanded_groups(nodes: &[CiLogNode]) -> HashSet<u32> {
    let mut out = HashSet::new();
    collect_smart_expanded(nodes, &mut out);
    out
}

fn collect_smart_expanded(nodes: &[CiLogNode], out: &mut HashSet<u32>) {
    for node in nodes {
        if let CiLogNode::Group {
            id,
            children,
            interesting,
            ..
        } = node
        {
            if *interesting {
                out.insert(*id);
            }
            collect_smart_expanded(children, out);
        }
    }
}

fn collect_group_ids(nodes: &[CiLogNode]) -> HashSet<u32> {
    let mut out = HashSet::new();
    collect_group_ids_into(nodes, &mut out);
    out
}

fn collect_group_ids_into(nodes: &[CiLogNode], out: &mut HashSet<u32>) {
    for node in nodes {
        if let CiLogNode::Group { id, children, .. } = node {
            out.insert(*id);
            collect_group_ids_into(children, out);
        }
    }
}

fn group_is_expanded(
    id: u32,
    interesting: bool,
    fold: &CiLogFoldState,
    smart_expanded: &HashSet<u32>,
) -> bool {
    match fold {
        // `interesting` covers the same set as `smart_expanded` for Smart mode.
        CiLogFoldState::Smart => smart_expanded.contains(&id) || interesting,
        CiLogFoldState::Manual(set) => set.contains(&id),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_nodes(
    nodes: &[CiLogNode],
    fold: &CiLogFoldState,
    smart_expanded: &HashSet<u32>,
    content_width: usize,
    bar: &Span<'static>,
    enclosing: Option<u32>,
    depth: usize,
    focus_group: Option<u32>,
    render: &mut CiLogRender,
) {
    let mut index = 0;
    while index < nodes.len() {
        match &nodes[index] {
            CiLogNode::Line(line) if line.kind == CiLogKind::Normal => {
                let run_end = spam_run_end(nodes, index);
                let run_len = run_end - index;
                if run_len >= 3 {
                    let mut compressed = line.clone();
                    compressed.message = format!("⋯ {run_len} similar lines");
                    append_parsed_line(
                        &mut render.lines,
                        &mut render.meta,
                        &compressed,
                        content_width,
                        bar,
                        LineRenderOpts {
                            is_group_header: false,
                            group_expanded: false,
                            group_interesting: false,
                            collapsed_line_count: None,
                            duration_label: None,
                            group_header_id: None,
                            enclosing_group: enclosing,
                            depth,
                            focused: false,
                            is_issue: false,
                        },
                    );
                    index = run_end;
                } else {
                    append_parsed_line(
                        &mut render.lines,
                        &mut render.meta,
                        line,
                        content_width,
                        bar,
                        LineRenderOpts {
                            is_group_header: false,
                            group_expanded: false,
                            group_interesting: false,
                            collapsed_line_count: None,
                            duration_label: None,
                            group_header_id: None,
                            enclosing_group: enclosing,
                            depth,
                            focused: false,
                            is_issue: false,
                        },
                    );
                    index += 1;
                }
            }
            CiLogNode::Line(line) => {
                let is_issue = matches!(line.kind, CiLogKind::Error | CiLogKind::Warning);
                append_parsed_line(
                    &mut render.lines,
                    &mut render.meta,
                    line,
                    content_width,
                    bar,
                    LineRenderOpts {
                        is_group_header: false,
                        group_expanded: false,
                        group_interesting: false,
                        collapsed_line_count: None,
                        duration_label: None,
                        group_header_id: None,
                        enclosing_group: enclosing,
                        depth,
                        focused: false,
                        is_issue,
                    },
                );
                index += 1;
            }
            CiLogNode::Group {
                id,
                header,
                children,
                interesting,
            } => {
                let expanded = group_is_expanded(*id, *interesting, fold, smart_expanded);
                let hidden_lines = (!expanded).then(|| count_group_lines(children));
                let duration = group_duration_label(header, children);
                let focused = focus_group == Some(*id);
                append_parsed_line(
                    &mut render.lines,
                    &mut render.meta,
                    header,
                    content_width,
                    bar,
                    LineRenderOpts {
                        is_group_header: true,
                        group_expanded: expanded,
                        group_interesting: *interesting,
                        collapsed_line_count: hidden_lines,
                        duration_label: duration.as_deref(),
                        group_header_id: Some(*id),
                        enclosing_group: Some(*id),
                        depth,
                        focused,
                        is_issue: false,
                    },
                );
                if expanded {
                    render_nodes(
                        children,
                        fold,
                        smart_expanded,
                        content_width,
                        bar,
                        Some(*id),
                        depth + 1,
                        focus_group,
                        render,
                    );
                }
                index += 1;
            }
        }
    }
}

struct LineRenderOpts<'a> {
    is_group_header: bool,
    group_expanded: bool,
    group_interesting: bool,
    collapsed_line_count: Option<usize>,
    duration_label: Option<&'a str>,
    group_header_id: Option<u32>,
    enclosing_group: Option<u32>,
    depth: usize,
    focused: bool,
    is_issue: bool,
}

fn spam_run_end(nodes: &[CiLogNode], start: usize) -> usize {
    let CiLogNode::Line(first) = &nodes[start] else {
        return start + 1;
    };
    if first.kind != CiLogKind::Normal {
        return start + 1;
    }
    let key = normalize_spam_message(&first.message);
    let mut end = start + 1;
    while end < nodes.len() {
        match &nodes[end] {
            CiLogNode::Line(line)
                if line.kind == CiLogKind::Normal
                    && normalize_spam_message(&line.message) == key =>
            {
                end += 1;
            }
            _ => break,
        }
    }
    end
}

fn normalize_spam_message(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut chars = message.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            out.push('#');
            while chars.peek().is_some_and(|n| n.is_ascii_digit()) {
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn count_group_lines(nodes: &[CiLogNode]) -> usize {
    nodes
        .iter()
        .map(|node| match node {
            CiLogNode::Line(_) => 1,
            CiLogNode::Group { children, .. } => 1 + count_group_lines(children),
        })
        .sum()
}

fn collect_group_times(header: &ParsedCiLogLine, children: &[CiLogNode], out: &mut Vec<u32>) {
    if let Some(secs) = header.time.as_deref().and_then(parse_hms_secs) {
        out.push(secs);
    }
    for node in children {
        match node {
            CiLogNode::Line(line) => {
                if let Some(secs) = line.time.as_deref().and_then(parse_hms_secs) {
                    out.push(secs);
                }
            }
            CiLogNode::Group {
                header, children, ..
            } => collect_group_times(header, children, out),
        }
    }
}

fn parse_hms_secs(time: &str) -> Option<u32> {
    let parts: Vec<&str> = time.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: u32 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let s: u32 = parts[2].parse().ok()?;
    Some(h * 3600 + m * 60 + s)
}

fn group_duration_secs(header: &ParsedCiLogLine, children: &[CiLogNode]) -> Option<u64> {
    let mut times = Vec::new();
    collect_group_times(header, children, &mut times);
    if times.len() < 2 {
        return None;
    }
    let first = times[0];
    let last = *times.last()?;
    let mut delta = last as i64 - first as i64;
    if delta < 0 {
        // Crossed midnight within the same job day.
        delta += 86_400;
    }
    Some(delta as u64)
}

fn format_group_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        let m = secs / 60;
        let s = secs % 60;
        if s > 0 {
            format!("{m}m {s}s")
        } else {
            format!("{m}m")
        }
    } else {
        format!("{secs}s")
    }
}

fn group_duration_label(header: &ParsedCiLogLine, children: &[CiLogNode]) -> Option<String> {
    group_duration_secs(header, children).map(format_group_duration)
}

fn interesting_header_style() -> Style {
    Style::default()
        .fg(crate::ui::theme::palette().ci_warn_fg)
        .add_modifier(Modifier::BOLD)
}

fn quiet_header_style(expanded: bool) -> Style {
    if expanded {
        Style::default()
            .fg(crate::ui::theme::white())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(crate::ui::theme::palette().ci_dim_fg)
            .add_modifier(Modifier::BOLD)
    }
}

fn append_parsed_line(
    lines: &mut Vec<Line<'static>>,
    meta: &mut Vec<CiLogLineMeta>,
    parsed: &ParsedCiLogLine,
    content_width: usize,
    bar: &Span<'static>,
    opts: LineRenderOpts<'_>,
) {
    let time_span = Span::styled(
        match &parsed.time {
            Some(t) => format!("{t:<width$}", width = TIME_WIDTH),
            None => format!("{:width$}", "", width = TIME_WIDTH),
        },
        dim_style(),
    );
    let gap = Span::raw(TIME_GAP);

    let mut head_spans: Vec<Span<'static>> = Vec::new();
    if opts.depth > 0 {
        head_spans.push(Span::raw(NEST_INDENT.repeat(opts.depth)));
    }
    if opts.is_group_header {
        let chevron = format!("{} ", crate::ui::icons::group_chevron(!opts.group_expanded));
        head_spans.push(Span::styled(
            chevron,
            Style::default()
                .fg(crate::ui::theme::cyan())
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        match parsed.kind {
            CiLogKind::Error => {
                head_spans.push(Span::styled(
                    "Error  ",
                    Style::default()
                        .fg(crate::ui::theme::red())
                        .add_modifier(Modifier::BOLD),
                ));
            }
            CiLogKind::Warning => {
                head_spans.push(Span::styled(
                    "Warning  ",
                    Style::default()
                        .fg(crate::ui::theme::yellow())
                        .add_modifier(Modifier::BOLD),
                ));
            }
            CiLogKind::Notice => {
                head_spans.push(Span::styled(
                    "Notice  ",
                    Style::default()
                        .fg(crate::ui::theme::blue())
                        .add_modifier(Modifier::BOLD),
                ));
            }
            CiLogKind::Debug => {
                head_spans.push(Span::styled("Debug  ", dim_style()));
            }
            CiLogKind::Command => {
                head_spans.push(Span::styled(
                    "$ ",
                    Style::default()
                        .fg(crate::ui::theme::magenta())
                        .add_modifier(Modifier::BOLD),
                ));
            }
            CiLogKind::Normal | CiLogKind::Group | CiLogKind::EndGroup => {}
        }
    }

    let message_style = if opts.is_group_header {
        if opts.group_interesting {
            interesting_header_style()
        } else {
            quiet_header_style(opts.group_expanded)
        }
    } else {
        Style::default()
    };

    let msg_spans = message_spans(&parsed.message, message_style);
    let gutter_width = TIME_WIDTH + TIME_GAP.len();
    let msg_width = content_width.saturating_sub(gutter_width);

    let mut first_line_spans = head_spans;
    first_line_spans.extend(msg_spans);
    if let Some(count) = opts.collapsed_line_count {
        let label = if count == 1 {
            "  · 1 line".to_string()
        } else {
            format!("  · {count} lines")
        };
        first_line_spans.push(Span::styled(label, dim_style()));
    }
    if let Some(duration) = opts.duration_label {
        first_line_spans.push(Span::styled(format!("  · {duration}"), dim_style()));
    }
    let message_line = Line::from(first_line_spans);

    let wrapped = wrap_line(message_line, msg_width.max(1));
    for (index, wrapped_line) in wrapped.into_iter().enumerate() {
        let mut spans = vec![bar.clone()];
        if index == 0 {
            spans.push(time_span.clone());
            spans.push(gap.clone());
        } else {
            spans.push(Span::raw(format!("{:width$}", "", width = gutter_width)));
        }
        spans.extend(wrapped_line.spans);
        if opts.focused {
            for span in &mut spans {
                span.style = span.style.bg(cursor_bg());
            }
        }
        lines.push(Line::from(spans));
        meta.push(CiLogLineMeta {
            group_header: if index == 0 {
                opts.group_header_id
            } else {
                None
            },
            enclosing_group: opts.enclosing_group,
            is_issue: opts.is_issue && index == 0,
        });
    }
}

fn message_spans(message: &str, base: Style) -> Vec<Span<'static>> {
    if message.is_empty() {
        return vec![Span::styled(String::new(), base)];
    }
    if !message.contains('\x1b') {
        return vec![Span::styled(strip_control_chars(message), base)];
    }
    match message.as_bytes().into_text() {
        Ok(text) => {
            let mut spans = Vec::new();
            for (line_idx, line) in text.lines.into_iter().enumerate() {
                if line_idx > 0 {
                    spans.push(Span::styled("\n".to_string(), base));
                }
                if line.spans.is_empty() {
                    spans.push(Span::styled(String::new(), base));
                } else {
                    for span in line.spans {
                        spans.push(Span::styled(
                            strip_control_chars(&span.content),
                            base.patch(span.style),
                        ));
                    }
                }
            }
            if spans.is_empty() {
                vec![Span::styled(strip_control_chars(message), base)]
            } else {
                spans
            }
        }
        Err(_) => vec![Span::styled(strip_control_chars(message), base)],
    }
}

fn build_ci_log_tree(body: &str) -> Vec<CiLogNode> {
    let lines: Vec<ParsedCiLogLine> = body.lines().filter_map(parse_ci_log_line).collect();
    let mut next_id = 0u32;
    let (nodes, _) = build_nodes(&lines, &mut 0, &mut next_id, false);
    // GitHub's UI folds at the *step* level (Set up job / Run … / Complete job).
    // Raw logs leave preamble lines and nested setup groups outside those markers,
    // so re-wrap top-level nodes into step sections to match that accordion.
    wrap_job_steps(nodes, &mut next_id)
}

/// Titles that correspond to GitHub job-log step headers.
fn is_job_step_title(title: &str) -> bool {
    title == "Set up job"
        || title.starts_with("Run ")
        || title.starts_with("Post ")
        || title.starts_with("Complete job")
}

fn is_job_step_group(node: &CiLogNode) -> bool {
    matches!(
        node,
        CiLogNode::Group { header, .. } if is_job_step_title(&header.message)
    )
}

fn node_is_interesting(node: &CiLogNode) -> bool {
    match node {
        CiLogNode::Group { interesting, .. } => *interesting,
        CiLogNode::Line(line) => line.kind == CiLogKind::Error,
    }
}

fn children_are_interesting(nodes: &[CiLogNode]) -> bool {
    nodes.iter().any(node_is_interesting)
}

fn first_child_time(nodes: &[CiLogNode]) -> Option<String> {
    for node in nodes {
        match node {
            CiLogNode::Line(line) => {
                if line.time.is_some() {
                    return line.time.clone();
                }
            }
            CiLogNode::Group {
                header, children, ..
            } => {
                if header.time.is_some() {
                    return header.time.clone();
                }
                if let Some(time) = first_child_time(children) {
                    return Some(time);
                }
            }
        }
    }
    None
}

fn synthetic_step_group(title: &str, children: Vec<CiLogNode>, next_id: &mut u32) -> CiLogNode {
    let interesting = children_are_interesting(&children);
    let id = *next_id;
    *next_id += 1;
    CiLogNode::Group {
        id,
        header: ParsedCiLogLine {
            time: first_child_time(&children),
            kind: CiLogKind::Group,
            message: title.to_string(),
        },
        children,
        interesting,
    }
}

fn append_nodes_to_last_step(steps: &mut Vec<CiLogNode>, extra: Vec<CiLogNode>) {
    if extra.is_empty() {
        return;
    }
    match steps.last_mut() {
        Some(CiLogNode::Group {
            children,
            interesting,
            ..
        }) => {
            *interesting |= children_are_interesting(&extra);
            children.extend(extra);
        }
        _ => steps.extend(extra),
    }
}

/// Re-group top-level nodes into GitHub-like job steps when step markers exist.
fn wrap_job_steps(nodes: Vec<CiLogNode>, next_id: &mut u32) -> Vec<CiLogNode> {
    if !nodes.iter().any(is_job_step_group) {
        return nodes;
    }

    let mut steps = Vec::new();
    let mut pending = Vec::new();

    for node in nodes {
        if is_job_step_group(&node) {
            if !pending.is_empty() {
                if steps.is_empty() {
                    steps.push(synthetic_step_group(
                        "Set up job",
                        std::mem::take(&mut pending),
                        next_id,
                    ));
                } else {
                    append_nodes_to_last_step(&mut steps, std::mem::take(&mut pending));
                }
            }
            steps.push(node);
        } else {
            pending.push(node);
        }
    }

    if !pending.is_empty() {
        if steps.is_empty() {
            steps.push(synthetic_step_group("Set up job", pending, next_id));
        } else {
            append_nodes_to_last_step(&mut steps, pending);
        }
    }

    steps
}

fn build_nodes(
    lines: &[ParsedCiLogLine],
    index: &mut usize,
    next_id: &mut u32,
    inside_group: bool,
) -> (Vec<CiLogNode>, bool) {
    let mut nodes = Vec::new();
    let mut interesting = false;

    while *index < lines.len() {
        let line = &lines[*index];
        match line.kind {
            CiLogKind::EndGroup if inside_group => {
                *index += 1;
                break;
            }
            CiLogKind::EndGroup => {
                // Orphan endgroup — ignore.
                *index += 1;
            }
            CiLogKind::Group => {
                let header = line.clone();
                *index += 1;
                let id = *next_id;
                *next_id += 1;
                let (children, child_interesting) = build_nodes(lines, index, next_id, true);
                let group_interesting = child_interesting;
                interesting |= group_interesting;
                nodes.push(CiLogNode::Group {
                    id,
                    header,
                    children,
                    interesting: group_interesting,
                });
            }
            CiLogKind::Error => {
                // Only ##[error] marks a failed step for auto-expand (GitHub-like).
                // ##[warning]/##[notice] stay navigable when visible, but do not expand.
                interesting = true;
                nodes.push(CiLogNode::Line(line.clone()));
                *index += 1;
            }
            _ => {
                nodes.push(CiLogNode::Line(line.clone()));
                *index += 1;
            }
        }
    }

    (nodes, interesting)
}

fn parse_ci_log_line(raw: &str) -> Option<ParsedCiLogLine> {
    let line = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let (time, rest) = split_actions_timestamp(line);
    let (kind, message) = classify_workflow_command(rest);
    Some(ParsedCiLogLine {
        time,
        kind,
        message: message.to_string(),
    })
}

/// Pull `HH:MM:SS` out of a leading `YYYY-MM-DDTHH:MM:SS(.frac)?Z ` prefix.
fn split_actions_timestamp(line: &str) -> (Option<String>, &str) {
    let bytes = line.as_bytes();
    if bytes.len() < 21 {
        return (None, line);
    }
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return (None, line);
    }
    if !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
        || !bytes[11..13].iter().all(u8::is_ascii_digit)
        || !bytes[14..16].iter().all(u8::is_ascii_digit)
        || !bytes[17..19].iter().all(u8::is_ascii_digit)
    {
        return (None, line);
    }

    let time = format!("{}:{}:{}", &line[11..13], &line[14..16], &line[17..19]);

    let mut idx = 19;
    if bytes.get(idx) == Some(&b'.') {
        idx += 1;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
    }
    if bytes.get(idx) != Some(&b'Z') {
        return (None, line);
    }
    idx += 1;
    if bytes.get(idx) == Some(&b' ') {
        idx += 1;
    }
    (Some(time), &line[idx..])
}

fn classify_workflow_command(message: &str) -> (CiLogKind, &str) {
    let trimmed = message.trim_start();

    if let Some(rest) = trimmed.strip_prefix("##[")
        && let Some(end) = rest.find(']')
    {
        let cmd = &rest[..end];
        let body = rest[end + 1..].trim_start();
        return match cmd {
            "endgroup" => (CiLogKind::EndGroup, body),
            "group" => (CiLogKind::Group, body),
            "error" => (CiLogKind::Error, body),
            "warning" => (CiLogKind::Warning, body),
            "notice" => (CiLogKind::Notice, body),
            "debug" => (CiLogKind::Debug, body),
            "command" => (CiLogKind::Command, body),
            _ => (CiLogKind::Normal, trimmed),
        };
    }

    if let Some(rest) = trimmed.strip_prefix("::")
        && let Some(end) = rest.find("::")
    {
        let head = &rest[..end];
        let body = &rest[end + 2..];
        let cmd = head.split_whitespace().next().unwrap_or(head);
        return match cmd {
            "endgroup" => (CiLogKind::EndGroup, body),
            "group" => (CiLogKind::Group, body),
            "error" => (CiLogKind::Error, body),
            "warning" => (CiLogKind::Warning, body),
            "notice" => (CiLogKind::Notice, body),
            "debug" => (CiLogKind::Debug, body),
            _ => (CiLogKind::Normal, trimmed),
        };
    }

    if let Some(body) = trimmed.strip_prefix("[command]") {
        return (CiLogKind::Command, body.trim_start());
    }

    (CiLogKind::Normal, trimmed)
}

fn strip_bom(body: &str) -> Cow<'_, str> {
    match body.strip_prefix('\u{feff}') {
        Some(rest) => Cow::Borrowed(rest),
        None => Cow::Borrowed(body),
    }
}

fn decode_caret_encoded_esc(body: &str) -> Cow<'_, str> {
    if !body.contains("^[[") && !body.contains("^[]") {
        return Cow::Borrowed(body);
    }
    Cow::Owned(body.replace("^[[", "\x1b[").replace("^[]", "\x1b]"))
}

fn normalize_st_terminated_osc(body: &str) -> Cow<'_, str> {
    let bytes = body.as_bytes();
    let mut search = 0;
    let mut copied_until = 0;
    let mut normalized = None::<String>;

    while search + 1 < bytes.len() {
        if bytes[search] != b'\x1b' || bytes[search + 1] != b']' {
            search += 1;
            continue;
        }

        let mut end = search + 2;
        while end < bytes.len() {
            if bytes[end] == b'\x07' {
                search = end + 1;
                break;
            }
            if end + 1 < bytes.len() && bytes[end] == b'\x1b' && bytes[end + 1] == b'\\' {
                let output = normalized.get_or_insert_with(|| String::with_capacity(body.len()));
                output.push_str(&body[copied_until..end]);
                output.push('\x07');
                copied_until = end + 2;
                search = copied_until;
                break;
            }
            end += 1;
        }
        if end == bytes.len() {
            break;
        }
    }

    match normalized {
        Some(mut normalized) => {
            normalized.push_str(&body[copied_until..]);
            Cow::Owned(normalized)
        }
        None => Cow::Borrowed(body),
    }
}

/// Resolve which group the cursor line should toggle.
pub(crate) fn group_id_at_line(meta: &[CiLogLineMeta], line: usize) -> Option<u32> {
    meta.get(line)
        .and_then(|m| m.group_header.or(m.enclosing_group))
}

pub(crate) fn header_line_for_group(meta: &[CiLogLineMeta], group_id: u32) -> Option<usize> {
    meta.iter().position(|m| m.group_header == Some(group_id))
}

pub(crate) fn toggle_group(fold: &CiLogFoldState, smart: &HashSet<u32>, id: u32) -> CiLogFoldState {
    let mut set = match fold {
        CiLogFoldState::Smart => smart.clone(),
        CiLogFoldState::Manual(set) => set.clone(),
    };
    if !set.remove(&id) {
        set.insert(id);
    }
    CiLogFoldState::Manual(set)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn line_text(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|s| s.content.to_string())
            .collect::<Vec<_>>()
            .join("")
    }

    fn render(body: &str, fold: &CiLogFoldState) -> (Vec<Line<'static>>, CiLogRender) {
        render_with_focus(body, fold, None)
    }

    fn render_with_focus(
        body: &str,
        fold: &CiLogFoldState,
        focus_group: Option<u32>,
    ) -> (Vec<Line<'static>>, CiLogRender) {
        let mut lines = Vec::new();
        let prefix = Span::raw("| ");
        let meta = append_ci_log_lines(&mut lines, body, 80, &prefix, fold, focus_group);
        (lines, meta)
    }

    #[test]
    fn split_actions_timestamp_keeps_hh_mm_ss_drops_date_and_fraction() {
        let (time, rest) =
            split_actions_timestamp("2026-07-21T20:21:47.6491362Z Current runner version");
        assert_eq!(time.as_deref(), Some("20:21:47"));
        assert_eq!(rest, "Current runner version");
    }

    #[test]
    fn split_actions_timestamp_accepts_whole_seconds() {
        let (time, rest) = split_actions_timestamp("2026-07-21T20:21:47Z hello");
        assert_eq!(time.as_deref(), Some("20:21:47"));
        assert_eq!(rest, "hello");
    }

    #[test]
    fn split_actions_timestamp_leaves_non_timestamp_lines() {
        let (time, rest) = split_actions_timestamp("not a timestamp line");
        assert_eq!(time, None);
        assert_eq!(rest, "not a timestamp line");
    }

    #[test]
    fn parse_endgroup_is_recognized() {
        let line = parse_ci_log_line("2026-07-21T20:21:47Z ##[endgroup]").unwrap();
        assert_eq!(line.kind, CiLogKind::EndGroup);
    }

    #[test]
    fn parse_group_strips_command_prefix() {
        let line =
            parse_ci_log_line("2026-07-21T20:21:47.6526377Z ##[group]Runner Image Provisioner")
                .unwrap();
        assert_eq!(line.kind, CiLogKind::Group);
        assert_eq!(line.message, "Runner Image Provisioner");
        assert_eq!(line.time.as_deref(), Some("20:21:47"));
    }

    #[test]
    fn parse_colon_group_and_warning() {
        let group = parse_ci_log_line("2026-07-21T20:21:47Z ::group::Setup").unwrap();
        assert_eq!(group.kind, CiLogKind::Group);
        assert_eq!(group.message, "Setup");

        let warn =
            parse_ci_log_line("2026-07-21T20:21:47Z ::warning file=a.rs::be careful").unwrap();
        assert_eq!(warn.kind, CiLogKind::Warning);
        assert_eq!(warn.message, "be careful");
    }

    #[test]
    fn parse_error_command() {
        let line = parse_ci_log_line("2026-07-21T20:21:51Z ##[error]Input required: key").unwrap();
        assert_eq!(line.kind, CiLogKind::Error);
        assert_eq!(line.message, "Input required: key");
    }

    #[test]
    fn parse_strips_leading_bom() {
        let tree = build_ci_log_tree("\u{feff}2026-07-21T20:21:47Z hello");
        assert!(matches!(
            &tree[0],
            CiLogNode::Line(line) if line.message == "hello"
        ));
    }

    #[test]
    fn smart_fold_collapses_quiet_groups() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Setup
2026-07-21T20:21:50Z Hosted Compute Agent
2026-07-21T20:21:50Z ##[endgroup]
";
        let (lines, _) = render(body, &CiLogFoldState::Smart);
        assert_eq!(lines.len(), 1);
        assert_eq!(line_text(&lines[0]), "| 20:21:47  ▸ Setup  · 1 line  · 3s");
    }

    #[test]
    fn smart_fold_wraps_setup_preamble_into_set_up_job_step() {
        let body = "\
2026-07-21T20:21:47Z Current runner version: '2.311.0'
2026-07-21T20:21:47Z ##[group]Runner Image
2026-07-21T20:21:47Z Ubuntu
2026-07-21T20:21:47Z ##[endgroup]
2026-07-21T20:21:48Z Prepare workflow directory
2026-07-21T20:21:49Z ##[group]Run actions/checkout@v4
2026-07-21T20:21:50Z Checking out
2026-07-21T20:21:51Z ##[endgroup]
2026-07-21T20:21:52Z ##[group]Complete job
2026-07-21T20:21:53Z Cleaning up
2026-07-21T20:21:54Z ##[endgroup]
";
        let (lines, _) = render(body, &CiLogFoldState::Smart);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
        // GitHub-like: only step headers when everything is quiet/collapsed.
        assert!(text.contains("▸ Set up job"));
        assert!(text.contains("▸ Run actions/checkout@v4"));
        assert!(text.contains("▸ Complete job"));
        assert!(!text.contains("Current runner version"));
        assert!(!text.contains("Prepare workflow directory"));
        assert!(!text.contains("Ubuntu"));
        assert!(!text.contains("▸ Runner Image"));
        assert!(!text.contains("Checking out"));
        assert!(!text.contains("Cleaning up"));
    }

    #[test]
    fn expanding_set_up_job_reveals_nested_setup_groups() {
        let body = "\
2026-07-21T20:21:47Z Current runner version: '2.311.0'
2026-07-21T20:21:47Z ##[group]Runner Image
2026-07-21T20:21:47Z Ubuntu
2026-07-21T20:21:47Z ##[endgroup]
2026-07-21T20:21:49Z ##[group]Run actions/checkout@v4
2026-07-21T20:21:50Z ok
2026-07-21T20:21:51Z ##[endgroup]
";
        // Set up job is the synthetic last id after Runner Image (0) + Run (1) → id 2
        let fold = CiLogFoldState::Manual(HashSet::from([2]));
        let (lines, _) = render(body, &fold);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(text.contains("▾ Set up job"));
        assert!(text.contains("Current runner version"));
        assert!(text.contains("▸ Runner Image"));
        assert!(!text.contains("Ubuntu"));
        assert!(text.contains("▸ Run actions/checkout@v4"));
    }

    #[test]
    fn smart_fold_shows_boilerplate_groups_collapsed() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Runner Image Provisioner
2026-07-21T20:21:47Z Hosted Compute Agent
2026-07-21T20:21:47Z ##[endgroup]
2026-07-21T20:21:48Z ##[group]Complete job
2026-07-21T20:21:48Z Cleaning up
2026-07-21T20:21:48Z ##[endgroup]
2026-07-21T20:21:49Z ##[group]Setup
2026-07-21T20:21:49Z ok
2026-07-21T20:21:49Z ##[endgroup]
";
        let (lines, _) = render(body, &CiLogFoldState::Smart);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
        // Complete job is a step marker → preamble becomes Set up job; trailing Setup
        // is absorbed into Complete job and hidden while collapsed.
        assert!(text.contains("▸ Set up job"));
        assert!(text.contains("▸ Complete job"));
        assert!(!text.contains("▸ Runner Image Provisioner"));
        assert!(!text.contains("▸ Setup"));
        assert!(!text.contains("Hosted Compute Agent"));
        assert!(!text.contains("Cleaning up"));
    }

    #[test]
    fn manual_fold_expands_selected_boilerplate_group() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Runner Image Provisioner
2026-07-21T20:21:47Z Hosted Compute Agent
2026-07-21T20:21:47Z ##[endgroup]
";
        let fold = CiLogFoldState::Manual(HashSet::from([0]));
        let (lines, _) = render(body, &fold);
        assert!(line_text(&lines[0]).contains("Runner Image Provisioner"));
        assert_eq!(line_text(&lines[1]), "| 20:21:47    Hosted Compute Agent");
    }

    #[test]
    fn smart_fold_expands_groups_with_errors() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Run tests
2026-07-21T20:21:48Z ok
2026-07-21T20:21:49Z ##[error]boom
2026-07-21T20:21:50Z ##[endgroup]
2026-07-21T20:21:51Z ##[group]Quiet setup
2026-07-21T20:21:52Z noop
2026-07-21T20:21:53Z ##[endgroup]
";
        let (lines, meta) = render(body, &CiLogFoldState::Smart);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(text.contains("▾ Run tests"));
        assert!(text.contains("Error  boom"));
        // Trailing non-step group is absorbed into the Run step; still collapsed nested.
        assert!(text.contains("▸ Quiet setup  · 1 line"));
        assert!(!text.contains("noop"));
        assert_eq!(meta.smart_expanded.len(), 1);
    }

    #[test]
    fn smart_fold_keeps_warning_only_groups_collapsed() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Lint
2026-07-21T20:21:48Z ##[warning]deprecated
2026-07-21T20:21:49Z ##[endgroup]
2026-07-21T20:21:50Z ##[group]Build
2026-07-21T20:21:51Z ok
2026-07-21T20:21:52Z ##[endgroup]
";
        let (lines, meta) = render(body, &CiLogFoldState::Smart);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(text.contains("▸ Lint"));
        assert!(text.contains("▸ Build"));
        assert!(!text.contains("Warning"));
        assert!(!text.contains("deprecated"));
        assert!(meta.smart_expanded.is_empty());
    }

    #[test]
    fn smart_fold_expands_ancestor_chain_for_nested_errors() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Run job
2026-07-21T20:21:48Z ##[group]inner
2026-07-21T20:21:49Z ##[error]boom
2026-07-21T20:21:50Z ##[endgroup]
2026-07-21T20:21:51Z ##[group]sibling
2026-07-21T20:21:52Z quiet
2026-07-21T20:21:53Z ##[endgroup]
2026-07-21T20:21:54Z ##[endgroup]
";
        let (lines, meta) = render(body, &CiLogFoldState::Smart);
        let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(text.contains("▾ Run job"));
        assert!(text.contains("▾ inner"));
        assert!(text.contains("Error  boom"));
        assert!(text.contains("▸ sibling"));
        assert!(!text.contains("quiet"));
        assert_eq!(meta.smart_expanded, HashSet::from([0, 1]));
    }

    #[test]
    fn manual_expand_shows_group_body() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Setup
2026-07-21T20:21:47Z Hosted Compute Agent
2026-07-21T20:21:47Z ##[endgroup]
";
        let fold = CiLogFoldState::Manual(HashSet::from([0]));
        let (lines, _) = render(body, &fold);
        assert_eq!(lines.len(), 2);
        assert!(line_text(&lines[0]).contains('▾'));
        assert_eq!(line_text(&lines[1]), "| 20:21:47    Hosted Compute Agent");
    }

    #[test]
    fn nest_indent_pads_nested_group_headers() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Outer
2026-07-21T20:21:48Z ##[group]Inner
2026-07-21T20:21:49Z nested
2026-07-21T20:21:50Z ##[endgroup]
2026-07-21T20:21:51Z ##[endgroup]
";
        let fold = CiLogFoldState::Manual(HashSet::from([0, 1]));
        let (lines, _) = render(body, &fold);
        assert!(line_text(&lines[0]).contains("▾ Outer"));
        assert!(line_text(&lines[1]).contains("  ▾ Inner"));
        assert!(line_text(&lines[2]).contains("    nested"));
    }

    #[test]
    fn progress_spam_compresses_similar_normal_lines() {
        let body = "\
2026-07-21T20:21:47Z downloading 1%
2026-07-21T20:21:48Z downloading 2%
2026-07-21T20:21:49Z downloading 3%
2026-07-21T20:21:50Z downloading 4%
2026-07-21T20:21:51Z done
";
        let (lines, _) = render(body, &CiLogFoldState::Smart);
        assert_eq!(lines.len(), 2);
        assert_eq!(line_text(&lines[0]), "| 20:21:47  ⋯ 4 similar lines");
        assert_eq!(line_text(&lines[1]), "| 20:21:51  done");
    }

    #[test]
    fn progress_spam_keeps_short_runs() {
        let body = "\
2026-07-21T20:21:47Z downloading 1%
2026-07-21T20:21:48Z downloading 2%
2026-07-21T20:21:49Z done
";
        let (lines, _) = render(body, &CiLogFoldState::Smart);
        assert_eq!(lines.len(), 3);
        assert!(line_text(&lines[0]).contains("downloading 1%"));
    }

    #[test]
    fn focus_group_applies_cursor_background() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Setup
2026-07-21T20:21:48Z ok
2026-07-21T20:21:49Z ##[endgroup]
";
        let (lines, _) = render_with_focus(body, &CiLogFoldState::Smart, Some(0));
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|span| span.style.bg == Some(cursor_bg()))
        );
    }

    #[test]
    fn issue_line_indexes_track_errors_and_warnings() {
        let body = "\
2026-07-21T20:21:47Z ##[group]Run
2026-07-21T20:21:48Z ok
2026-07-21T20:21:49Z ##[error]boom
2026-07-21T20:21:50Z ##[warning]careful
2026-07-21T20:21:51Z ##[endgroup]
";
        let (lines, meta) = render(body, &CiLogFoldState::Smart);
        assert!(meta.meta.iter().any(|m| m.is_issue));
        assert_eq!(meta.issue_line_indexes.len(), 2);
        for &idx in &meta.issue_line_indexes {
            assert!(meta.meta[idx].is_issue);
            let text = line_text(&lines[idx]);
            assert!(text.contains("Error") || text.contains("Warning"));
        }
    }

    #[test]
    fn toggle_group_materializes_smart_then_flips() {
        let smart = HashSet::from([1u32]);
        let next = toggle_group(&CiLogFoldState::Smart, &smart, 0);
        assert_eq!(next, CiLogFoldState::Manual(HashSet::from([1, 0])));
        let next = toggle_group(&next, &smart, 1);
        assert_eq!(next, CiLogFoldState::Manual(HashSet::from([0])));
    }

    #[test]
    fn group_id_at_line_uses_header_or_enclosing() {
        let meta = vec![
            CiLogLineMeta {
                group_header: Some(3),
                enclosing_group: Some(3),
                is_issue: false,
            },
            CiLogLineMeta {
                group_header: Some(0),
                enclosing_group: Some(0),
                is_issue: false,
            },
            CiLogLineMeta {
                group_header: None,
                enclosing_group: Some(0),
                is_issue: false,
            },
            CiLogLineMeta::default(),
        ];
        assert_eq!(group_id_at_line(&meta, 0), Some(3));
        assert_eq!(group_id_at_line(&meta, 1), Some(0));
        assert_eq!(group_id_at_line(&meta, 2), Some(0));
        assert_eq!(group_id_at_line(&meta, 3), None);
        assert_eq!(header_line_for_group(&meta, 0), Some(1));
        assert_eq!(header_line_for_group(&meta, 3), Some(0));
    }

    #[test]
    fn append_keeps_ansi_colors_in_message() {
        let (lines, _) = render(
            "2026-07-21T20:21:47Z plain \x1b[31mfailed\x1b[0m done",
            &CiLogFoldState::Smart,
        );
        assert_eq!(line_text(&lines[0]), "| 20:21:47  plain failed done");
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|span| span.content == "failed" && span.style.fg == Some(Color::Red))
        );
    }

    #[test]
    fn append_neutralizes_terminal_control_chars_but_keeps_colors() {
        let (lines, _) = render(
            "\x1b[31mred\x1b[0m \x1b]52;c;SGVsbG8=\x07 \u{9b}2J\nbell\x07 \u{9b}2J",
            &CiLogFoldState::Smart,
        );
        assert!(
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .all(|span| !span.content.contains(char::is_control)),
            "{lines:?}"
        );
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|span| span.content == "red" && span.style.fg == Some(Color::Red))
        );
    }

    #[test]
    fn append_converts_caret_encoded_ansi() {
        let (lines, _) = render("plain ^[[31mfailed^[[0m done", &CiLogFoldState::Smart);
        assert_eq!(line_text(&lines[0]), "|           plain failed done");
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|span| span.content == "failed" && span.style.fg == Some(Color::Red))
        );
    }

    #[test]
    fn append_keeps_osc_hyperlink_labels() {
        let (lines, _) = render(
            "open \x1b]8;;https://example.com\x1b\\details\x1b]8;;\x1b\\ now",
            &CiLogFoldState::Smart,
        );
        assert_eq!(line_text(&lines[0]), "|           open details now");
    }

    #[test]
    fn append_error_shows_colored_label() {
        let (lines, _) = render(
            "2026-07-21T20:21:51Z ##[error]Input required: key",
            &CiLogFoldState::Smart,
        );
        assert_eq!(
            line_text(&lines[0]),
            "| 20:21:51  Error  Input required: key"
        );
    }

    #[test]
    fn append_keeps_color_when_wrapping() {
        let mut lines = Vec::new();
        let prefix = Span::raw("| ");
        append_ci_log_lines(
            &mut lines,
            "2026-07-21T20:21:47Z \x1b[31mabcdef\x1b[0m",
            17,
            &prefix,
            &CiLogFoldState::Smart,
            None,
        );
        assert!(lines.len() >= 2);
        assert!(lines.iter().all(|line| {
            line.spans
                .iter()
                .any(|span| !span.content.is_empty() && span.style.fg == Some(Color::Red))
        }));
    }

    #[test]
    fn format_group_duration_examples() {
        assert_eq!(format_group_duration(3), "3s");
        assert_eq!(format_group_duration(72), "1m 12s");
        assert_eq!(format_group_duration(120), "2m");
    }

    #[test]
    fn group_duration_handles_midnight_wrap() {
        let header = ParsedCiLogLine {
            time: Some("23:59:50".into()),
            kind: CiLogKind::Group,
            message: "Night".into(),
        };
        let children = vec![CiLogNode::Line(ParsedCiLogLine {
            time: Some("00:00:05".into()),
            kind: CiLogKind::Normal,
            message: "ok".into(),
        })];
        assert_eq!(group_duration_secs(&header, &children), Some(15));
    }
}
