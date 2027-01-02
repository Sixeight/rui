//! Pure-Rust Mermaid diagram renderer (via `mermaid-rs-renderer` + `resvg`)
//! styled in high-contrast Kanagawa Wave (Dark) & Kanagawa Lotus (Light) palettes matching `rui`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Result, anyhow};
use mermaid_rs_renderer::{
    Graph, Layout, LayoutConfig, Theme, compute_layout,
    layout::{DiagramData, TextBlock},
    parse_mermaid, render_svg,
};
use unicode_width::UnicodeWidthChar;

pub(crate) const MERMAID_URL_PREFIX: &str = "rui-mermaid://";

const MAX_MERMAID_CACHE_ENTRIES: usize = 64;

/// Shared system font database for `usvg` / `resvg` text layout inside SVGs
/// (loaded once per process so Japanese/CJK & sans-serif labels render crisply).
fn svg_fontdb() -> &'static Arc<resvg::usvg::fontdb::Database> {
    static FONTDB: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    FONTDB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
}

fn mermaid_image_cache() -> &'static Mutex<HashMap<String, image::DynamicImage>> {
    static CACHE: OnceLock<Mutex<HashMap<String, image::DynamicImage>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Build an Obsidian/modern high-contrast Kanagawa-themed `mermaid_rs_renderer::Theme`.
pub(crate) fn kanagawa_mermaid_theme(light: bool) -> Theme {
    let mut theme = Theme::modern();
    theme.font_size = 16.5;
    theme.font_family = "sans-serif, \"Noto Sans CJK JP\", \"Noto Sans\", \"DejaVu Sans\", \"Liberation Sans\", \"Hiragino Sans\", \"Apple Color Emoji\", \"Noto Color Emoji\"".to_string();

    if light {
        // Kanagawa Lotus (Light) — crisp dark ink on warm paper
        theme.background = "#F4F1E8".to_string();
        theme.primary_color = "#ECE7D9".to_string();
        theme.primary_border_color = "#2A726F".to_string();
        theme.primary_text_color = "#181822".to_string();
        theme.text_color = "#181822".to_string();
        theme.line_color = "#3E4761".to_string();
        theme.secondary_color = "#E1ECF5".to_string();
        theme.tertiary_color = "#EFE8F5".to_string();
        theme.edge_label_background = "#F4F1E8".to_string();
        theme.cluster_background = "#ECE8DC".to_string();
        theme.cluster_border = "#8F8A7C".to_string();
        theme.sequence_actor_fill = "#ECE7D9".to_string();
        theme.sequence_actor_border = "#2A726F".to_string();
        theme.sequence_actor_line = "#8F8A7C".to_string();
        theme.sequence_note_fill = "#F8EED3".to_string();
        theme.sequence_note_border = "#9A6700".to_string();
        theme.sequence_activation_fill = "#D9E7F2".to_string();
        theme.sequence_activation_border = "#1C62B2".to_string();
        theme.pie_title_text_color = "#181822".to_string();
        theme.pie_section_text_color = "#181822".to_string();
        theme.pie_legend_text_color = "#3B3B47".to_string();
        theme.pie_stroke_color = "#F4F1E8".to_string();
        theme.pie_outer_stroke_color = "#BAB6AE".to_string();
    } else {
        // Kanagawa Wave (Dark) — high-contrast ivory ink & bright cyan/blue strokes
        theme.background = "#181822".to_string();
        theme.primary_color = "#24273A".to_string();
        theme.primary_border_color = "#7FB4CA".to_string();
        theme.primary_text_color = "#F3EFE2".to_string();
        theme.text_color = "#F3EFE2".to_string();
        theme.line_color = "#B7C9E8".to_string();
        theme.secondary_color = "#232C42".to_string();
        theme.tertiary_color = "#2E263D".to_string();
        theme.edge_label_background = "#181822".to_string();
        theme.cluster_background = "#1F202E".to_string();
        theme.cluster_border = "#636982".to_string();
        theme.sequence_actor_fill = "#24273A".to_string();
        theme.sequence_actor_border = "#7FB4CA".to_string();
        theme.sequence_actor_line = "#68708A".to_string();
        theme.sequence_note_fill = "#332C1E".to_string();
        theme.sequence_note_border = "#E6C384".to_string();
        theme.sequence_activation_fill = "#2B3A55".to_string();
        theme.sequence_activation_border = "#7E9CD8".to_string();
        theme.pie_title_text_color = "#F3EFE2".to_string();
        theme.pie_section_text_color = "#16161D".to_string();
        theme.pie_legend_text_color = "#DCD7BA".to_string();
        theme.pie_stroke_color = "#181822".to_string();
        theme.pie_outer_stroke_color = "#636982".to_string();
        theme.pie_colors = [
            "#7FB4CA".to_string(),
            "#7E9CD8".to_string(),
            "#E6C384".to_string(),
            "#98BB6C".to_string(),
            "#E46876".to_string(),
            "#957FB8".to_string(),
            "#FFA066".to_string(),
            "#7AA89F".to_string(),
            "#D27E99".to_string(),
            "#A3D4D5".to_string(),
            "#C0A36E".to_string(),
            "#938AA9".to_string(),
        ];
    }

    theme
}

pub(crate) fn build_mermaid_layout(source: &str, light: bool) -> Result<Layout> {
    let parsed = parse_mermaid(source).map_err(|e| anyhow!("mermaid parse: {e}"))?;
    let theme = kanagawa_mermaid_theme(light);
    let config = LayoutConfig::default();
    let mut layout = compute_layout(&parsed.graph, &theme, &config);
    if matches!(layout.diagram, DiagramData::Sequence(_)) {
        polish_sequence_layout(&parsed.graph, &mut layout, &theme, &config);
    }
    Ok(layout)
}

/// Render a Mermaid diagram source string to a crisp HiDPI `image::DynamicImage`.
pub(crate) fn render_mermaid_to_image(source: &str, light: bool) -> Result<image::DynamicImage> {
    let layout = build_mermaid_layout(source, light)?;
    let theme = kanagawa_mermaid_theme(light);
    let config = LayoutConfig::default();
    let is_sequence = matches!(layout.diagram, DiagramData::Sequence(_));
    let raw_svg = render_svg(&layout, &theme, &config);
    let svg = polish_rendered_svg(&raw_svg, is_sequence, &layout);
    rasterize_svg(&svg, light)
}

/// Approximate proportional glyph advance in ems (matching system sans-serif + CJK fonts).
fn char_advance_em(ch: char) -> f32 {
    if ch.is_ascii() {
        match ch {
            'i' | 'I' | 'l' | '1' | '|' | '!' | '.' | ',' | ':' | ';' | '\'' | '`' => 0.34,
            'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '{' | '}' | '/' | '\\' | '-' | ' ' => {
                0.44
            }
            'W' | 'M' | 'm' | '@' | '%' | '&' | '#' => 0.80,
            'A'..='Z' => 0.68,
            _ => 0.58,
        }
    } else if ch.width().unwrap_or(1) >= 2 {
        1.04
    } else {
        0.62
    }
}

fn line_width_em(line: &str) -> f32 {
    line.chars().map(char_advance_em).sum()
}

/// Split explicit `<br/>`, `<br />`, `<br>`, or `\n` breaks from Mermaid label strings.
fn split_mermaid_breaks(raw: &str) -> Vec<String> {
    let mut normalized = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rem = &raw[i..];
            if let Some(close) = rem.find('>') {
                let tag = rem[1..close].trim();
                let is_br = tag.eq_ignore_ascii_case("br")
                    || tag.eq_ignore_ascii_case("br/")
                    || tag.eq_ignore_ascii_case("br /");
                if is_br {
                    normalized.push('\n');
                    i += close + 1;
                    continue;
                }
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        normalized.push(ch);
        i += ch.len_utf8();
    }
    normalized
        .split('\n')
        .map(|s| s.trim().to_string())
        .collect()
}

/// Wrap a single explicit line only when it exceeds `max_em`, preferring natural break
/// boundaries: whitespace first, then right before `(`, then after `.`, `/`, `,`, `:`, `-`.
fn wrap_readable_line(line: &str, max_em: f32) -> Vec<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || line_width_em(trimmed) <= max_em {
        return vec![trimmed.to_string()];
    }

    let mut out = Vec::new();
    let mut rest = trimmed;

    while line_width_em(rest) > max_em {
        let mut acc = 0.0f32;
        let min_em = max_em * 0.35;
        let mut best_space: Option<usize> = None;
        let mut best_paren: Option<usize> = None;
        let mut best_punct: Option<usize> = None;
        let mut overflow_break: Option<usize> = None;

        for (byte_idx, ch) in rest.char_indices() {
            let next_byte = byte_idx + ch.len_utf8();
            let ch_w = char_advance_em(ch);
            if acc <= max_em {
                if acc >= min_em {
                    if ch.is_whitespace() {
                        best_space = Some(byte_idx);
                    } else if ch == '(' && byte_idx > 0 {
                        best_paren = Some(byte_idx);
                    } else if matches!(ch, '.' | '/' | ',' | ':' | '-') && next_byte < rest.len() {
                        best_punct = Some(next_byte);
                    }
                }
            } else if overflow_break.is_none() {
                if ch.is_whitespace() || (ch == '(' && byte_idx > 0) {
                    overflow_break = Some(byte_idx);
                } else if matches!(ch, '.' | '/' | ',' | ':' | '-') && next_byte < rest.len() {
                    overflow_break = Some(next_byte);
                }
            }
            acc += ch_w;
        }

        let split_at = best_space.or(best_paren).or(best_punct).or(overflow_break);
        let Some(idx) = split_at else {
            break;
        };
        let head = rest[..idx].trim();
        let tail = rest[idx..].trim();
        if head.is_empty() || tail.is_empty() {
            break;
        }
        out.push(head.to_string());
        rest = tail;
    }

    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn measure_readable_text(
    raw: &str,
    font_size: f32,
    line_height_ratio: f32,
    max_em: f32,
) -> TextBlock {
    let mut lines = Vec::new();
    for segment in split_mermaid_breaks(raw) {
        if segment.is_empty() {
            lines.push(String::new());
        } else {
            lines.extend(wrap_readable_line(&segment, max_em));
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    let max_line_em = lines
        .iter()
        .map(|l| line_width_em(l))
        .fold(0.0f32, f32::max);
    let width = (max_line_em * font_size * 1.03).max(font_size * 0.8);
    let height = (lines.len().max(1) as f32) * font_size * line_height_ratio;
    TextBlock {
        lines,
        width,
        height,
    }
}

/// Piecewise-linear mapping from original sequence lifeline X centers to polished X centers.
fn remap_x(x: f32, old_centers: &[f32], new_centers: &[f32]) -> f32 {
    if old_centers.is_empty() || new_centers.len() != old_centers.len() {
        return x;
    }
    if old_centers.len() == 1 {
        return x + (new_centers[0] - old_centers[0]);
    }
    if x <= old_centers[0] {
        return new_centers[0] + (x - old_centers[0]);
    }
    let last = old_centers.len() - 1;
    if x >= old_centers[last] {
        return new_centers[last] + (x - old_centers[last]);
    }
    for i in 0..last {
        let a = old_centers[i];
        let b = old_centers[i + 1];
        if x >= a && x <= b {
            let span = (b - a).max(1e-4);
            let t = (x - a) / span;
            return new_centers[i] + t * (new_centers[i + 1] - new_centers[i]);
        }
    }
    x
}

/// Fix `mermaid-rs-renderer`'s sequence layout issues so long participant names never
/// overflow their boxes and long message labels stay cleanly centered above their arrows
/// (never ejected outside the diagram bounds).
fn polish_sequence_layout(
    graph: &Graph,
    layout: &mut Layout,
    theme: &Theme,
    config: &LayoutConfig,
) {
    let DiagramData::Sequence(seq) = &mut layout.diagram else {
        return;
    };
    if seq.lifelines.is_empty() {
        return;
    }

    // Order participants left-to-right by their computed lifeline X coordinate.
    let mut lane_order: Vec<usize> = (0..seq.lifelines.len()).collect();
    lane_order.sort_by(|&a, &b| seq.lifelines[a].x.total_cmp(&seq.lifelines[b].x));

    let participants: Vec<String> = lane_order
        .iter()
        .map(|&idx| seq.lifelines[idx].id.clone())
        .collect();
    let old_centers: Vec<f32> = lane_order.iter().map(|&idx| seq.lifelines[idx].x).collect();
    let participant_idx: HashMap<&str, usize> = participants
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();

    let font_size = theme.font_size;
    let lh_ratio = config.label_line_height;

    // 1. Re-measure participant labels with generous wrapping so identifiers like
    //    `accidentrecord.GRPCService` stay intact and widen their box cleanly.
    let mut actor_labels: Vec<TextBlock> = Vec::with_capacity(participants.len());
    let mut actor_widths: Vec<f32> = Vec::with_capacity(participants.len());
    let mut max_actor_label_h = 0.0f32;

    for id in &participants {
        let raw = graph
            .nodes
            .get(id)
            .map(|n| n.label.as_str())
            .unwrap_or(id.as_str());
        let tb = measure_readable_text(raw, font_size, lh_ratio, 26.0);
        max_actor_label_h = max_actor_label_h.max(tb.height);
        actor_widths.push((tb.width + 28.0).max(142.0));
        actor_labels.push(tb);
    }
    let actor_h = (max_actor_label_h + 22.0).max(54.0);

    // 2. Re-measure message labels with natural wrapping (e.g. before `(`) so short
    //    conditions stay on one line while long RPC signatures wrap cleanly at `(`.
    for (idx, edge) in layout.edges.iter_mut().enumerate() {
        if let Some(raw_edge) = graph.edges.get(idx)
            && let Some(raw_label) = raw_edge.label.as_deref()
        {
            edge.label = Some(measure_readable_text(raw_label, font_size, lh_ratio, 25.0));
        }
    }

    // 3. Compute per-gap lane pitches that comfortably fit both adjacent actor boxes AND
    //    every message label spanning that gap.
    let n = participants.len();
    let mut pitches: Vec<f32> = (0..n.saturating_sub(1))
        .map(|i| ((actor_widths[i] + actor_widths[i + 1]) * 0.5 + 24.0).max(176.0))
        .collect();

    for edge in &layout.edges {
        let (Some(&from_i), Some(&to_i)) = (
            participant_idx.get(edge.from.as_str()),
            participant_idx.get(edge.to.as_str()),
        ) else {
            continue;
        };
        if from_i == to_i {
            continue;
        }
        let left = from_i.min(to_i);
        let right = from_i.max(to_i);
        if let Some(label) = edge.label.as_ref() {
            let required_span = label.width + 30.0;
            let current_span: f32 = pitches[left..right].iter().sum();
            if current_span < required_span {
                let extra = (required_span - current_span) / ((right - left) as f32);
                for pitch in &mut pitches[left..right] {
                    *pitch += extra;
                }
            }
        }
    }

    let mut new_centers = Vec::with_capacity(n);
    new_centers.push(actor_widths[0] * 0.5);
    for pitch in &pitches {
        let prev = *new_centers.last().unwrap_or(&0.0);
        new_centers.push(prev + *pitch);
    }

    // 4. Apply new X coordinates & actor box dimensions across all sequence elements.
    for (i, id) in participants.iter().enumerate() {
        let cx = new_centers[i];
        let w = actor_widths[i];
        let tb = actor_labels[i].clone();
        if let Some(node) = layout.nodes.get_mut(id) {
            node.x = cx - w * 0.5;
            node.y = 0.0;
            node.width = w;
            node.height = actor_h;
            node.label = tb;
        }
    }

    for footbox in &mut seq.footboxes {
        if let Some(&i) = participant_idx.get(footbox.id.as_str()) {
            let cx = new_centers[i];
            let w = actor_widths[i];
            footbox.x = cx - w * 0.5;
            footbox.width = w;
            footbox.height = actor_h;
            footbox.label = actor_labels[i].clone();
        }
    }

    for lifeline in &mut seq.lifelines {
        if let Some(&i) = participant_idx.get(lifeline.id.as_str()) {
            lifeline.x = new_centers[i];
            lifeline.y1 = actor_h;
        }
    }

    for act in &mut seq.activations {
        if let Some(&i) = participant_idx.get(act.participant.as_str()) {
            act.x += new_centers[i] - old_centers[i];
        } else {
            act.x = remap_x(act.x, &old_centers, &new_centers);
        }
    }

    for note in &mut seq.notes {
        let new_left = remap_x(note.x, &old_centers, &new_centers);
        let new_right = remap_x(note.x + note.width, &old_centers, &new_centers);
        let center = (new_left + new_right) * 0.5;
        let width = (new_right - new_left).max(note.width);
        note.x = center - width * 0.5;
        note.width = width;
    }

    for frame in &mut seq.frames {
        let new_left = remap_x(frame.x, &old_centers, &new_centers);
        let new_right = remap_x(frame.x + frame.width, &old_centers, &new_centers);
        let dx_left = new_left - frame.x;
        frame.x = new_left;
        frame.width = (new_right - new_left).max(frame.label_box.2 + 24.0);
        frame.label_box.0 += dx_left;
        frame.label.x += dx_left;
        for sec in &mut frame.section_labels {
            sec.x = remap_x(sec.x, &old_centers, &new_centers);
        }
    }

    for bx in &mut seq.boxes {
        let new_left = remap_x(bx.x, &old_centers, &new_centers);
        let new_right = remap_x(bx.x + bx.width, &old_centers, &new_centers);
        bx.x = new_left;
        bx.width = (new_right - new_left).max(bx.width);
    }

    for num in &mut seq.numbers {
        num.x = remap_x(num.x, &old_centers, &new_centers);
    }

    for edge in &mut layout.edges {
        let from_idx = participant_idx.get(edge.from.as_str()).copied();
        let to_idx = participant_idx.get(edge.to.as_str()).copied();
        match (from_idx, to_idx) {
            (Some(fi), Some(ti)) if fi != ti => {
                let y = edge.points.first().map(|p| p.1).unwrap_or(actor_h + 48.0);
                let fx = new_centers[fi];
                let tx = new_centers[ti];
                edge.points = vec![(fx, y), (tx, y)];
                if let Some((sx, sy)) = edge.start_label_anchor {
                    edge.start_label_anchor = Some((remap_x(sx, &old_centers, &new_centers), sy));
                }
                if let Some((ex, ey)) = edge.end_label_anchor {
                    edge.end_label_anchor = Some((remap_x(ex, &old_centers, &new_centers), ey));
                }
            }
            (Some(fi), _) => {
                let dx = new_centers[fi] - old_centers[fi];
                for p in &mut edge.points {
                    p.0 += dx;
                }
                if let Some((lx, ly)) = edge.label_anchor {
                    edge.label_anchor = Some((lx + dx, ly));
                }
                if let Some((sx, sy)) = edge.start_label_anchor {
                    edge.start_label_anchor = Some((sx + dx, sy));
                }
                if let Some((ex, ey)) = edge.end_label_anchor {
                    edge.end_label_anchor = Some((ex + dx, ey));
                }
            }
            _ => {}
        }
    }

    // 5. Guarantee comfortable vertical spacing so multiline labels never touch the arrow
    //    above them, and center every horizontal message label cleanly above its arrow.
    let mut edge_order: Vec<usize> = (0..layout.edges.len()).collect();
    edge_order.sort_by(|&a, &b| {
        let ya = layout.edges[a].points.first().map(|p| p.1).unwrap_or(0.0);
        let yb = layout.edges[b].points.first().map(|p| p.1).unwrap_or(0.0);
        ya.total_cmp(&yb)
    });

    let label_gap = 9.0f32;
    let top_clear_pad = 16.0f32;
    let mut prev_bottom_y = actor_h;

    for (pos, &e_idx) in edge_order.iter().enumerate() {
        let is_horizontal = layout.edges[e_idx].from != layout.edges[e_idx].to;
        let cur_y = layout.edges[e_idx]
            .points
            .first()
            .map(|p| p.1)
            .unwrap_or(prev_bottom_y + 48.0);
        let label_h = layout.edges[e_idx]
            .label
            .as_ref()
            .map(|l| l.height)
            .unwrap_or(0.0);
        let min_y = if is_horizontal {
            prev_bottom_y + (label_h + label_gap + top_clear_pad).max(46.0)
        } else {
            prev_bottom_y + 38.0
        };
        if cur_y < min_y {
            let dy = min_y - cur_y;
            let threshold = cur_y - 0.5;
            for &later_idx in &edge_order[pos..] {
                for p in &mut layout.edges[later_idx].points {
                    p.1 += dy;
                }
                if let Some((_, ly)) = &mut layout.edges[later_idx].label_anchor {
                    *ly += dy;
                }
                if let Some((_, sy)) = &mut layout.edges[later_idx].start_label_anchor {
                    *sy += dy;
                }
                if let Some((_, ey)) = &mut layout.edges[later_idx].end_label_anchor {
                    *ey += dy;
                }
            }
            for note in &mut seq.notes {
                if note.y >= threshold {
                    note.y += dy;
                }
            }
            for act in &mut seq.activations {
                if act.y >= threshold {
                    act.y += dy;
                } else if act.y + act.height >= threshold {
                    act.height += dy;
                }
            }
            for frame in &mut seq.frames {
                if frame.y >= threshold {
                    frame.y += dy;
                    frame.label_box.1 += dy;
                    frame.label.y += dy;
                    for sec in &mut frame.section_labels {
                        sec.y += dy;
                    }
                    for div in &mut frame.dividers {
                        *div += dy;
                    }
                } else if frame.y + frame.height >= threshold {
                    frame.height += dy;
                    for sec in &mut frame.section_labels {
                        if sec.y >= threshold {
                            sec.y += dy;
                        }
                    }
                    for div in &mut frame.dividers {
                        if *div >= threshold {
                            *div += dy;
                        }
                    }
                }
            }
            for bx in &mut seq.boxes {
                bx.height += dy;
            }
            for num in &mut seq.numbers {
                if num.y >= threshold {
                    num.y += dy;
                }
            }
            for footbox in &mut seq.footboxes {
                footbox.y += dy;
            }
            for lifeline in &mut seq.lifelines {
                lifeline.y2 += dy;
            }
        }

        let updated_bottom = layout.edges[e_idx]
            .points
            .iter()
            .map(|p| p.1)
            .fold(prev_bottom_y, f32::max);
        if is_horizontal && let Some(label) = layout.edges[e_idx].label.as_ref() {
            let start = layout.edges[e_idx].points[0];
            let end = *layout.edges[e_idx].points.last().unwrap_or(&start);
            let mid_x = (start.0 + end.0) * 0.5;
            let arrow_y = start.1;
            layout.edges[e_idx].label_anchor =
                Some((mid_x, arrow_y - label_gap - label.height * 0.5));
        } else if !is_horizontal && let Some(label) = layout.edges[e_idx].label.as_ref() {
            let loop_max_x = layout.edges[e_idx]
                .points
                .iter()
                .map(|p| p.0)
                .fold(f32::NEG_INFINITY, f32::max);
            let loop_min_y = layout.edges[e_idx]
                .points
                .iter()
                .map(|p| p.1)
                .fold(f32::INFINITY, f32::min);
            if loop_max_x.is_finite() && loop_min_y.is_finite() {
                layout.edges[e_idx].label_anchor = Some((
                    loop_max_x + 10.0 + label.width * 0.5,
                    (loop_min_y + updated_bottom) * 0.5,
                ));
            }
        }
        prev_bottom_y = updated_bottom;
    }

    let mut content_bottom = prev_bottom_y;
    for note in &seq.notes {
        content_bottom = content_bottom.max(note.y + note.height);
    }
    for frame in &seq.frames {
        content_bottom = content_bottom.max(frame.y + frame.height);
    }
    let footbox_y = content_bottom + 28.0;
    for footbox in &mut seq.footboxes {
        footbox.y = footbox_y;
    }
    for lifeline in &mut seq.lifelines {
        lifeline.y2 = footbox_y;
    }

    // 6. Recompute tight bounding box & normalize origin to (0, 0).
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    let mut include_rect = |x: f32, y: f32, w: f32, h: f32| {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + w);
        max_y = max_y.max(y + h);
    };

    for node in layout.nodes.values() {
        include_rect(node.x, node.y, node.width, node.height);
    }
    for footbox in &seq.footboxes {
        include_rect(footbox.x, footbox.y, footbox.width, footbox.height);
    }
    for note in &seq.notes {
        include_rect(note.x, note.y, note.width, note.height);
    }
    for frame in &seq.frames {
        include_rect(frame.x, frame.y, frame.width, frame.height);
    }
    for bx in &seq.boxes {
        include_rect(bx.x, bx.y, bx.width, bx.height);
    }
    for edge in &layout.edges {
        for &(px, py) in &edge.points {
            include_rect(px, py, 0.0, 0.0);
        }
        if let (Some(label), Some((lx, ly))) = (&edge.label, edge.label_anchor) {
            include_rect(
                lx - label.width * 0.5 - 4.0,
                ly - label.height * 0.5 - 2.0,
                label.width + 8.0,
                label.height + 4.0,
            );
        }
    }

    if min_x.is_finite() && min_y.is_finite() && max_x > min_x && max_y > min_y {
        if min_x.abs() > 1e-3 || min_y.abs() > 1e-3 {
            let sx = -min_x;
            let sy = -min_y;
            for node in layout.nodes.values_mut() {
                node.x += sx;
                node.y += sy;
            }
            for footbox in &mut seq.footboxes {
                footbox.x += sx;
                footbox.y += sy;
            }
            for lifeline in &mut seq.lifelines {
                lifeline.x += sx;
                lifeline.y1 += sy;
                lifeline.y2 += sy;
            }
            for act in &mut seq.activations {
                act.x += sx;
                act.y += sy;
            }
            for note in &mut seq.notes {
                note.x += sx;
                note.y += sy;
            }
            for frame in &mut seq.frames {
                frame.x += sx;
                frame.y += sy;
                frame.label_box.0 += sx;
                frame.label_box.1 += sy;
                frame.label.x += sx;
                frame.label.y += sy;
                for sec in &mut frame.section_labels {
                    sec.x += sx;
                    sec.y += sy;
                }
                for div in &mut frame.dividers {
                    *div += sy;
                }
            }
            for bx in &mut seq.boxes {
                bx.x += sx;
                bx.y += sy;
            }
            for num in &mut seq.numbers {
                num.x += sx;
                num.y += sy;
            }
            for edge in &mut layout.edges {
                for p in &mut edge.points {
                    p.0 += sx;
                    p.1 += sy;
                }
                if let Some((lx, ly)) = &mut edge.label_anchor {
                    *lx += sx;
                    *ly += sy;
                }
                if let Some((lx, ly)) = &mut edge.start_label_anchor {
                    *lx += sx;
                    *ly += sy;
                }
                if let Some((lx, ly)) = &mut edge.end_label_anchor {
                    *lx += sx;
                    *ly += sy;
                }
            }
        }
        layout.width = (max_x - min_x).max(1.0);
        layout.height = (max_y - min_y).max(1.0);
    }
}

/// Apply crisp Obsidian-style visual polish to `mermaid-rs-renderer`'s SVG output:
/// - Dashed, clearly legible sequence lifelines instead of faint 0.5px hairlines
/// - Slightly rounder, bolder actor cards & message arrows
/// - Tighter horizontal viewBox padding so diagrams fill inline slots at higher legibility
fn polish_rendered_svg(svg: &str, is_sequence: bool, layout: &Layout) -> String {
    if !is_sequence {
        return svg.to_string();
    }

    let mut out = svg
        // Visible dashed lifelines (mermaid-rs-renderer emits 0.5px solid hairlines)
        .replace(
            "stroke-width=\"0.5\"/>",
            "stroke-width=\"1.3\" stroke-dasharray=\"5 4\"/>",
        )
        // Crisper rounded actor/footbox cards
        .replace("rx=\"3\" ry=\"3\" fill=", "rx=\"6\" ry=\"6\" fill=")
        .replace("stroke-width=\"1.0\"/>", "stroke-width=\"1.5\"/>")
        // Crisper message arrows
        .replace(
            "class=\"edgePath\"",
            "class=\"edgePath\" data-polished=\"1\"",
        )
        .replace("stroke-width=\"1.5\"", "stroke-width=\"1.8\"")
        // Remove distracting box outline around sequence edge label halos
        .replace(
            "stroke-opacity=\"0.30\" stroke-width=\"0.8\"",
            "stroke-opacity=\"0.00\" stroke-width=\"0\"",
        );

    // Trim `mermaid-rs-renderer`'s hardcoded 50px left/right sequence viewBox padding
    // down to a balanced 16px margin so diagrams don't waste horizontal space.
    let pad_x = 16.0f32;
    let pad_y = 12.0f32;
    let tight_w = (layout.width + pad_x * 2.0).max(1.0);
    let tight_h = (layout.height + pad_y * 2.0).max(1.0);
    if let Some(vb_start) = out.find("viewBox=\"")
        && let Some(vb_end) = out[vb_start + 9..].find('"')
    {
        let old_vb = &out[vb_start..vb_start + 9 + vb_end + 1];
        let new_vb = format!(
            "viewBox=\"{:.2} {:.2} {:.2} {:.2}\"",
            -pad_x, -pad_y, tight_w, tight_h
        );
        out = out.replacen(old_vb, &new_vb, 1);
    }
    if let Some(w_start) = out.find(" width=\"")
        && let Some(w_end) = out[w_start + 8..].find('"')
    {
        let old_w = &out[w_start..w_start + 8 + w_end + 1];
        out = out.replacen(old_w, &format!(" width=\"{tight_w:.2}\""), 1);
    }
    if let Some(h_start) = out.find(" height=\"")
        && let Some(h_end) = out[h_start + 9..].find('"')
    {
        let old_h = &out[h_start..h_start + 9 + h_end + 1];
        out = out.replacen(old_h, &format!(" height=\"{tight_h:.2}\""), 1);
    }
    out
}

fn rasterize_svg(svg: &str, light: bool) -> Result<image::DynamicImage> {
    let mut opt = resvg::usvg::Options {
        fontdb: Arc::clone(svg_fontdb()),
        font_family: "sans-serif".to_string(),
        ..resvg::usvg::Options::default()
    };
    opt.default_size = resvg::usvg::Size::from_wh(800.0, 480.0).unwrap();

    let tree = resvg::usvg::Tree::from_str(svg, &opt).map_err(|e| anyhow!("usvg parse: {e}"))?;
    let size = tree.size();
    let base_w = size.width().max(1.0);
    let base_h = size.height().max(1.0);

    // Render at crisp Retina density (up to 2.5x, clamped to 2400x1600 so both
    // inline Kitty U=1 placements and `zi` full-screen zoom stay razor sharp).
    let scale = (2.5f32).min(2400.0 / base_w).min(1600.0 / base_h).max(0.5);
    let pad = (6.0 * scale).round() as u32;
    let content_w = (base_w * scale).ceil().max(1.0) as u32;
    let content_h = (base_h * scale).ceil().max(1.0) as u32;
    let px_w = content_w + pad * 2;
    let px_h = content_h + pad * 2;

    let mut pixmap = tiny_skia::Pixmap::new(px_w, px_h)
        .ok_or_else(|| anyhow!("failed to allocate mermaid pixmap {px_w}x{px_h}"))?;
    let bg = if light {
        tiny_skia::Color::from_rgba8(244, 241, 232, 255)
    } else {
        tiny_skia::Color::from_rgba8(24, 24, 34, 255)
    };
    pixmap.fill(bg);

    let transform =
        tiny_skia::Transform::from_scale(scale, scale).post_translate(pad as f32, pad as f32);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // Convert premultiplied RGBA from tiny-skia back to straight RGBA for `image::RgbaImage`.
    let mut raw = pixmap.take();
    for px in raw.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = f32::from(a) / 255.0;
            px[0] = (f32::from(px[0]) / af).min(255.0) as u8;
            px[1] = (f32::from(px[1]) / af).min(255.0) as u8;
            px[2] = (f32::from(px[2]) / af).min(255.0) as u8;
        }
    }
    let rgba = image::RgbaImage::from_raw(px_w, px_h, raw)
        .ok_or_else(|| anyhow!("invalid mermaid rgba buffer"))?;
    Ok(image::DynamicImage::ImageRgba8(rgba))
}

/// Render and cache a Mermaid diagram under a synthetic `rui-mermaid://` URL.
/// Returns `None` if `mermaid-rs-renderer` cannot parse/render the source (letting
/// `rui-tui` fall back cleanly to `ma` / code block rendering).
pub(crate) fn render_and_cache_mermaid_url(source: &str, light: bool) -> Option<String> {
    let hash = crate::hash_str(source);
    let mode = if light { "light" } else { "dark" };
    let url = format!("{MERMAID_URL_PREFIX}{mode}/{hash:016x}");

    if let Ok(cache) = mermaid_image_cache().lock()
        && cache.contains_key(&url)
    {
        return Some(url);
    }

    let img = render_mermaid_to_image(source, light).ok()?;
    if let Ok(mut cache) = mermaid_image_cache().lock() {
        if cache.len() >= MAX_MERMAID_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(url.clone(), img);
    }
    Some(url)
}

/// Look up a previously rendered `rui-mermaid://` image from the in-memory cache.
pub(crate) fn resolve_mermaid_url(url: &str) -> Option<image::DynamicImage> {
    if !url.starts_with(MERMAID_URL_PREFIX) {
        return None;
    }
    mermaid_image_cache().lock().ok()?.get(url).cloned()
}

/// Rewrite top-level fenced ` ```mermaid ` (or `~~~mermaid`) blocks in `markdown` into
/// `![mermaid](rui-mermaid://...)` image links so `rui-tui`'s native image pipeline
/// displays them as crisp HiDPI diagrams (and supports `zi` full-screen zoom).
///
/// Any diagram that fails to parse or render is left untouched so `ma` handles it as a fallback.
pub(crate) fn rewrite_mermaid_fences_to_images(markdown: &str, light: bool) -> String {
    if !markdown.contains("mermaid") && !markdown.contains("MERMAID") {
        return markdown.to_string();
    }

    let mut out = String::with_capacity(markdown.len());
    let mut lines = markdown.lines().peekable();
    let mut in_other_fence: Option<(char, usize)> = None;

    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let indent_len = line.len() - trimmed.len();
        let indent = &line[..indent_len];

        if let Some((fence_ch, fence_len)) = in_other_fence {
            out.push_str(line);
            out.push('\n');
            if is_closing_fence(trimmed, fence_ch, fence_len) {
                in_other_fence = None;
            }
            continue;
        }

        if let Some((fence_ch, fence_len, info)) = parse_opening_fence(trimmed) {
            let lang = info.split_whitespace().next().unwrap_or("");
            if lang.eq_ignore_ascii_case("mermaid") && !trimmed.starts_with('>') {
                let mut raw_block = String::new();
                raw_block.push_str(line);
                raw_block.push('\n');
                let mut body = String::new();
                let mut closed = false;
                for inner in lines.by_ref() {
                    raw_block.push_str(inner);
                    raw_block.push('\n');
                    if is_closing_fence(inner.trim_start(), fence_ch, fence_len) {
                        closed = true;
                        break;
                    }
                    body.push_str(inner);
                    body.push('\n');
                }
                if closed
                    && !body.trim().is_empty()
                    && let Some(url) = render_and_cache_mermaid_url(&body, light)
                {
                    out.push_str(indent);
                    out.push_str("![mermaid](");
                    out.push_str(&url);
                    out.push_str(")\n");
                } else {
                    out.push_str(&raw_block);
                }
                continue;
            } else {
                in_other_fence = Some((fence_ch, fence_len));
            }
        }

        out.push_str(line);
        out.push('\n');
    }

    if !markdown.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

fn parse_opening_fence(trimmed: &str) -> Option<(char, usize, &str)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == ch as u8).count();
    if count < 3 {
        return None;
    }
    let info = trimmed[count..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((ch, count, info))
}

fn is_closing_fence(trimmed: &str, fence_ch: char, min_len: usize) -> bool {
    let count = trimmed.bytes().take_while(|&b| b == fence_ch as u8).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG_RPC_SEQUENCE: &str = "\
sequenceDiagram
    participant SC as driver-management<br/>salary_calculator
    participant GRPC as accidentrecord.GRPCService
    participant H as taxi-master-data<br/>gRPC handler
    participant S as accident.Service
    SC->>GRPC: CountNonVictimAccidentsByEmployeeInMonth(empID, start, end)
    GRPC->>H: gRPC<br/>CountNonVictimAccidentsByEmployeeInMonth
    H->>S: CountNonVictimAccidentsByEmployeeInPeriod(empID, from, to)
    S-->>H: 件数<br/>(fault_category != 'victim')
    H-->>GRPC: Response{count}
    GRPC-->>SC: int
";

    #[test]
    fn sequence_layout_fits_actor_boxes_and_centers_long_message_labels() {
        let layout = build_mermaid_layout(LONG_RPC_SEQUENCE, false).expect("sequence layout");

        // Every participant box must be wider than its rendered text (no overflow on
        // `accidentrecord.GRPCService`).
        for node in layout.nodes.values() {
            assert!(
                node.width >= node.label.width + 20.0,
                "actor `{}` box width {:.1} is too narrow for label width {:.1}",
                node.id,
                node.width,
                node.label.width
            );
        }

        let min_actor_x = layout
            .nodes
            .values()
            .map(|n| n.x)
            .fold(f32::INFINITY, f32::min);
        let max_actor_right = layout
            .nodes
            .values()
            .map(|n| n.x + n.width)
            .fold(f32::NEG_INFINITY, f32::max);

        // Every horizontal message label must stay centered between its sender & receiver
        // lifelines, never ejected outside the diagram bounds.
        let mut prev_arrow_y = 0.0f32;
        for edge in &layout.edges {
            if edge.from == edge.to {
                continue;
            }
            let start = edge.points.first().copied().expect("edge start");
            let end = edge.points.last().copied().expect("edge end");
            let mid_x = (start.0 + end.0) * 0.5;
            let arrow_y = start.1;
            if let Some(label) = edge.label.as_ref() {
                let (lx, ly) = edge.label_anchor.expect("edge label anchor");
                assert!(
                    (lx - mid_x).abs() <= 2.0,
                    "label {:?} at x={lx:.1} drifted from arrow midpoint {mid_x:.1}",
                    label.lines
                );
                assert!(
                    ly < arrow_y,
                    "label {:?} at y={ly:.1} should be above arrow y={arrow_y:.1}",
                    label.lines
                );
                let label_top = ly - label.height * 0.5;
                if prev_arrow_y > 0.0 {
                    assert!(
                        label_top > prev_arrow_y + 2.0,
                        "label {:?} top {label_top:.1} overlaps previous arrow y={prev_arrow_y:.1}",
                        label.lines
                    );
                }
                let label_left = lx - label.width * 0.5;
                let label_right = lx + label.width * 0.5;
                assert!(
                    label_left >= min_actor_x - 4.0 && label_right <= max_actor_right + 4.0,
                    "label {:?} [{label_left:.1}..{label_right:.1}] spills outside actors [{min_actor_x:.1}..{max_actor_right:.1}]",
                    label.lines
                );
            }
            prev_arrow_y = arrow_y;
        }
    }

    #[test]
    fn renders_complex_sequence_with_alt_notes_activations_and_self_calls() {
        let complex = "\
sequenceDiagram
    participant C as Client
    participant API as gateway.APIService
    participant DB as Postgres
    C->>+API: CreateOrder(items, coupon)
    API->>API: ValidatePayload()
    alt Valid Request
        API->>DB: INSERT INTO orders
        DB-->>API: order_id
        Note over API,DB: Committed transaction
    else Invalid
        API-->>C: 400 Bad Request
    end
    API-->>-C: 201 Created
";
        let layout = build_mermaid_layout(complex, false).expect("complex sequence layout");
        for node in layout.nodes.values() {
            assert!(node.width >= node.label.width + 16.0);
        }
        let img = render_mermaid_to_image(complex, false).expect("render complex sequence");
        assert!(img.width() > 200 && img.height() > 200);
    }

    #[test]
    fn renders_flowchart_and_sequence_diagrams_in_dark_and_light_modes() {
        let flowchart = "\
flowchart LR
    A[Client] --> B{Router}
    B -->|Allowed| C[Upstream]
    B -->|Throttled| D[429 Retry-After]
";
        for light in [false, true] {
            let img1 = render_mermaid_to_image(flowchart, light).unwrap();
            assert!(img1.width() > 100 && img1.height() > 50);
            let img2 = render_mermaid_to_image(LONG_RPC_SEQUENCE, light).unwrap();
            assert!(img2.width() > 100 && img2.height() > 50);
        }
    }

    #[test]
    fn rewrites_mermaid_fences_to_cached_image_urls_and_keeps_other_code_blocks() {
        let md = "\
# Overview

```rust
fn main() {}
```

```mermaid
flowchart LR
    A[Start] --> B[End]
```
";
        let rewritten = rewrite_mermaid_fences_to_images(md, false);
        assert!(rewritten.contains("```rust\nfn main() {}\n```"));
        assert!(rewritten.contains("![mermaid](rui-mermaid://dark/"));

        let url = rewritten
            .split("![mermaid](")
            .nth(1)
            .and_then(|s| s.split(')').next())
            .expect("mermaid image url");
        let cached = resolve_mermaid_url(url).expect("cached mermaid image");
        assert!(cached.width() > 60 && cached.height() > 40);
    }
}
