use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MediaKind {
    Image,
    Video,
}

struct ActiveLink {
    range: Range<usize>,
    dest_url: String,
    media_kind: Option<MediaKind>,
    label: String,
    inner_images: Vec<(String, String)>,
}

struct ActiveImage {
    range: Range<usize>,
    url: String,
    alt: String,
}

/// Normalizes media syntax inside Markdown and HTML tables so `mat` keeps
/// images inside their table cells instead of emitting them outside the table.
pub(crate) fn normalize_table_media(markdown: &str) -> String {
    if !markdown.contains('|') && !contains_ascii_ignore_case(markdown, "<table") {
        return markdown.to_string();
    }

    let mut replacements: Vec<(Range<usize>, String)> = Vec::new();
    let mut in_table_cell = false;
    let mut html_table_depth: usize = 0;
    let mut in_html_cell = false;
    let mut active_link: Option<ActiveLink> = None;
    let mut active_image: Option<ActiveImage> = None;
    let mut pending_text_range: Option<Range<usize>> = None;

    let flush_pending_text =
        |pending: &mut Option<Range<usize>>,
         in_table_cell: bool,
         in_html_cell: bool,
         replacements: &mut Vec<(Range<usize>, String)>| {
            let Some(text_range) = pending.take() else {
                return;
            };
            let source = &markdown[text_range.clone()];
            for (local_range, url, kind) in raw_media_url_ranges(source) {
                let range =
                    text_range.start + local_range.start..text_range.start + local_range.end;
                let replacement = if in_table_cell {
                    match kind {
                        MediaKind::Image => markdown_image("", url),
                        MediaKind::Video => inline_video_fallback("", url),
                    }
                } else if in_html_cell {
                    match kind {
                        MediaKind::Image => html_block_img(markdown, &range, "", url),
                        MediaKind::Video => html_block_video(markdown, &range, "", url),
                    }
                } else {
                    continue;
                };
                replacements.push((range, replacement));
            }
        };

    for (event, range) in Parser::new_ext(markdown, super::md_options()).into_offset_iter() {
        let is_plain_text = matches!(event, Event::Text(_))
            && (in_table_cell || in_html_cell)
            && active_link.is_none()
            && active_image.is_none();
        if !is_plain_text {
            flush_pending_text(
                &mut pending_text_range,
                in_table_cell,
                in_html_cell,
                &mut replacements,
            );
        }

        match event {
            Event::Start(Tag::TableCell) => {
                in_table_cell = true;
            }
            Event::End(TagEnd::TableCell) => {
                in_table_cell = false;
                active_link = None;
                active_image = None;
            }
            Event::Html(_) if !in_table_cell => {
                process_html_table_chunk(
                    markdown,
                    range,
                    &mut html_table_depth,
                    &mut in_html_cell,
                    &mut replacements,
                );
            }
            Event::Start(Tag::Link { dest_url, .. }) if in_table_cell || in_html_cell => {
                let dest_url = dest_url.into_string();
                let media_kind = media_kind_for_url(&dest_url);
                active_link = Some(ActiveLink {
                    range,
                    dest_url,
                    media_kind,
                    label: String::new(),
                    inner_images: Vec::new(),
                });
            }
            Event::End(TagEnd::Link) if active_link.is_some() => {
                if let Some(link) = active_link.take()
                    && let Some(kind) = link.media_kind
                {
                    let replacement = if in_table_cell {
                        match kind {
                            MediaKind::Image => {
                                if !link.inner_images.is_empty() {
                                    link.inner_images
                                        .iter()
                                        .map(|(alt, url)| markdown_image(alt, url))
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                } else {
                                    let alt = if link.label.trim() == link.dest_url.trim() {
                                        ""
                                    } else {
                                        link.label.trim()
                                    };
                                    markdown_image(alt, &link.dest_url)
                                }
                            }
                            MediaKind::Video => {
                                inline_video_fallback(link.label.trim(), &link.dest_url)
                            }
                        }
                    } else {
                        match kind {
                            MediaKind::Image => {
                                if !link.inner_images.is_empty() {
                                    let tags = link
                                        .inner_images
                                        .iter()
                                        .map(|(alt, url)| html_img_tag(alt, url))
                                        .collect::<Vec<_>>()
                                        .join("\n");
                                    wrap_html_block_if_needed(markdown, &link.range, &tags)
                                } else {
                                    let alt = if link.label.trim() == link.dest_url.trim() {
                                        ""
                                    } else {
                                        link.label.trim()
                                    };
                                    html_block_img(markdown, &link.range, alt, &link.dest_url)
                                }
                            }
                            MediaKind::Video => html_block_video(
                                markdown,
                                &link.range,
                                link.label.trim(),
                                &link.dest_url,
                            ),
                        }
                    };
                    replacements.push((link.range, replacement));
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) if in_table_cell || in_html_cell => {
                active_image = Some(ActiveImage {
                    range,
                    url: dest_url.into_string(),
                    alt: String::new(),
                });
            }
            Event::End(TagEnd::Image) if active_image.is_some() => {
                if let Some(image) = active_image.take() {
                    if let Some(link) = active_link.as_mut() {
                        if link.media_kind.is_some() {
                            link.inner_images.push((image.alt, image.url));
                        } else if in_html_cell {
                            let tag =
                                html_block_img(markdown, &image.range, &image.alt, &image.url);
                            replacements.push((image.range, tag));
                        }
                    } else if in_html_cell {
                        let tag = html_block_img(markdown, &image.range, &image.alt, &image.url);
                        replacements.push((image.range, tag));
                    }
                }
            }
            Event::InlineHtml(_) if (in_table_cell || in_html_cell) && active_image.is_none() => {
                let raw = &markdown[range.clone()];
                if let Some((kind, url, alt)) = parse_html_media_tag(raw) {
                    match kind {
                        MediaKind::Image => {
                            if let Some(link) = active_link.as_mut()
                                && link.media_kind.is_some()
                            {
                                link.inner_images.push((alt, url));
                            } else if in_table_cell {
                                replacements.push((range, markdown_image(&alt, &url)));
                            } else {
                                let tag = html_block_img(markdown, &range, &alt, &url);
                                replacements.push((range, tag));
                            }
                        }
                        MediaKind::Video => {
                            if active_link
                                .as_ref()
                                .is_none_or(|link| link.media_kind.is_none())
                            {
                                if in_table_cell {
                                    replacements.push((range, inline_video_fallback(&alt, &url)));
                                } else {
                                    let tag = html_block_video(markdown, &range, &alt, &url);
                                    replacements.push((range, tag));
                                }
                            }
                        }
                    }
                }
            }
            Event::Text(text) => {
                if let Some(image) = active_image.as_mut() {
                    image.alt.push_str(text.as_ref());
                } else if let Some(link) = active_link.as_mut() {
                    link.label.push_str(text.as_ref());
                } else if in_table_cell || in_html_cell {
                    match pending_text_range.as_mut() {
                        Some(pending) if pending.end == range.start => {
                            pending.end = range.end;
                        }
                        _ => {
                            flush_pending_text(
                                &mut pending_text_range,
                                in_table_cell,
                                in_html_cell,
                                &mut replacements,
                            );
                            pending_text_range = Some(range);
                        }
                    }
                }
            }
            Event::Code(code) => {
                if let Some(image) = active_image.as_mut() {
                    image.alt.push_str(code.as_ref());
                } else if let Some(link) = active_link.as_mut() {
                    link.label.push_str(code.as_ref());
                }
            }
            _ => {}
        }
    }

    flush_pending_text(
        &mut pending_text_range,
        in_table_cell,
        in_html_cell,
        &mut replacements,
    );

    if replacements.is_empty() {
        return markdown.to_string();
    }

    replacements.sort_by_key(|(range, _)| (range.start, range.end));
    let mut non_overlapping: Vec<(Range<usize>, String)> = Vec::with_capacity(replacements.len());
    for (range, replacement) in replacements {
        if non_overlapping
            .last()
            .is_some_and(|(prev, _)| range.start < prev.end)
        {
            continue;
        }
        non_overlapping.push((range, replacement));
    }

    let mut result = markdown.to_string();
    for (range, replacement) in non_overlapping.into_iter().rev() {
        result.replace_range(range, &replacement);
    }
    result
}

fn process_html_table_chunk(
    markdown: &str,
    chunk_range: Range<usize>,
    html_table_depth: &mut usize,
    in_html_cell: &mut bool,
    replacements: &mut Vec<(Range<usize>, String)>,
) {
    let chunk = &markdown[chunk_range.clone()];
    let mut offset = 0;

    while offset < chunk.len() {
        let rest = &chunk[offset..];
        if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(end) => {
                    offset += end + 3;
                    continue;
                }
                None => break,
            }
        }
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            if *html_table_depth > 0 && *in_html_cell {
                collect_markdown_media_in_html_cell_text(
                    &rest[..end],
                    chunk_range.start + offset,
                    replacements,
                );
            }
            offset += end;
            continue;
        }

        let Some(tag_end) = find_html_tag_end(rest) else {
            break;
        };
        let tag = &rest[..tag_end];
        if let Some(name) = html_tag_name(tag) {
            match name.as_str() {
                "table" => *html_table_depth += 1,
                "/table" => {
                    *html_table_depth = html_table_depth.saturating_sub(1);
                    if *html_table_depth == 0 {
                        *in_html_cell = false;
                    }
                }
                "td" | "th" if *html_table_depth > 0 => *in_html_cell = true,
                "/td" | "/th" | "tr" | "/tr" if *html_table_depth > 0 => *in_html_cell = false,
                _ => {}
            }
        }
        offset += tag_end;
    }
}

fn collect_markdown_media_in_html_cell_text(
    segment: &str,
    base_offset: usize,
    replacements: &mut Vec<(Range<usize>, String)>,
) {
    if !segment.contains("![") && !segment.contains("https://") {
        return;
    }

    let mut active_image: Option<ActiveImage> = None;
    let mut active_link: Option<ActiveLink> = None;

    for (event, range) in Parser::new_ext(segment, super::md_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                let dest_url = dest_url.into_string();
                let media_kind = media_kind_for_url(&dest_url);
                active_link = Some(ActiveLink {
                    range,
                    dest_url,
                    media_kind,
                    label: String::new(),
                    inner_images: Vec::new(),
                });
            }
            Event::End(TagEnd::Link) => {
                if let Some(link) = active_link.take()
                    && let Some(kind) = link.media_kind
                {
                    let replacement = match kind {
                        MediaKind::Image => {
                            if !link.inner_images.is_empty() {
                                link.inner_images
                                    .iter()
                                    .map(|(alt, url)| html_img_tag(alt, url))
                                    .collect::<Vec<_>>()
                                    .join("")
                            } else {
                                let alt = if link.label.trim() == link.dest_url.trim() {
                                    ""
                                } else {
                                    link.label.trim()
                                };
                                html_img_tag(alt, &link.dest_url)
                            }
                        }
                        MediaKind::Video => html_video_tag(link.label.trim(), &link.dest_url),
                    };
                    replacements.push((
                        base_offset + link.range.start..base_offset + link.range.end,
                        replacement,
                    ));
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                active_image = Some(ActiveImage {
                    range,
                    url: dest_url.into_string(),
                    alt: String::new(),
                });
            }
            Event::End(TagEnd::Image) => {
                if let Some(image) = active_image.take() {
                    if let Some(link) = active_link.as_mut()
                        && link.media_kind.is_some()
                    {
                        link.inner_images.push((image.alt, image.url));
                    } else {
                        replacements.push((
                            base_offset + image.range.start..base_offset + image.range.end,
                            html_img_tag(&image.alt, &image.url),
                        ));
                    }
                }
            }
            Event::Text(text) => {
                if let Some(image) = active_image.as_mut() {
                    image.alt.push_str(text.as_ref());
                } else if let Some(link) = active_link.as_mut() {
                    link.label.push_str(text.as_ref());
                } else {
                    let source = &segment[range.clone()];
                    for (local_range, url, kind) in raw_media_url_ranges(source) {
                        let replacement = match kind {
                            MediaKind::Image => html_img_tag("", url),
                            MediaKind::Video => html_video_tag("", url),
                        };
                        replacements.push((
                            base_offset + range.start + local_range.start
                                ..base_offset + range.start + local_range.end,
                            replacement,
                        ));
                    }
                }
            }
            Event::Code(code) => {
                if let Some(image) = active_image.as_mut() {
                    image.alt.push_str(code.as_ref());
                } else if let Some(link) = active_link.as_mut() {
                    link.label.push_str(code.as_ref());
                }
            }
            _ => {}
        }
    }
}

fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

fn find_html_tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    text.char_indices().find_map(|(i, c)| {
        match (quote, c) {
            (Some(q), c) if q == c => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (None, '>') => return Some(i + 1),
            _ => {}
        }
        None
    })
}

fn html_tag_name(tag: &str) -> Option<String> {
    let inner = tag.strip_prefix('<')?.strip_suffix('>')?.trim_start();
    if inner.is_empty() || inner.starts_with('!') || inner.starts_with('?') {
        return None;
    }
    let name = inner
        .split(|c: char| c.is_ascii_whitespace() || c == '/')
        .next()?;
    let name = if let Some(rest) = inner.strip_prefix('/') {
        let closing = rest
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()?;
        format!("/{closing}")
    } else {
        name.to_string()
    };
    (!name.is_empty()).then(|| name.to_ascii_lowercase())
}

fn parse_html_media_tag(tag: &str) -> Option<(MediaKind, String, String)> {
    let trimmed = tag.trim();
    let inner = trimmed.strip_prefix('<')?.strip_suffix('>')?.trim();
    if inner.starts_with('/') || inner.starts_with('!') || inner.starts_with('?') {
        return None;
    }
    let name_end = inner
        .find(|c: char| c.is_ascii_whitespace() || c == '/')
        .unwrap_or(inner.len());
    let name = inner[..name_end].to_ascii_lowercase();
    let kind = match name.as_str() {
        "img" => MediaKind::Image,
        "video" | "source" => MediaKind::Video,
        _ => return None,
    };

    let mut src = None;
    let mut alt = None;
    let mut rest = &inner[name_end..];
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            break;
        }
        let attr_end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
            .unwrap_or(rest.len());
        let attr_name = &rest[..attr_end];
        rest = rest[attr_end..].trim_start();
        let value = if let Some(after_eq) = rest.strip_prefix('=') {
            let after_eq = after_eq.trim_start();
            if let Some(quote) = after_eq.chars().next().filter(|c| *c == '\'' || *c == '"') {
                let value_rest = &after_eq[1..];
                if let Some(close) = value_rest.find(quote) {
                    rest = &value_rest[close + 1..];
                    Some(&value_rest[..close])
                } else {
                    rest = "";
                    None
                }
            } else {
                let end = after_eq
                    .find(|c: char| c.is_ascii_whitespace() || c == '>')
                    .unwrap_or(after_eq.len());
                let val = after_eq[..end].trim_end_matches('/');
                rest = &after_eq[end..];
                Some(val)
            }
        } else {
            if attr_end == 0 {
                break;
            }
            None
        };

        if let Some(val) = value {
            if attr_name.eq_ignore_ascii_case("src") {
                src = Some(decode_basic_html_entities(val));
            } else if attr_name.eq_ignore_ascii_case("alt") {
                alt = Some(decode_basic_html_entities(val));
            }
        }
    }

    let url = src?;
    let url = url.trim().to_string();
    if url.is_empty() {
        return None;
    }
    Some((kind, url, alt.unwrap_or_default()))
}

fn decode_basic_html_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn is_github_attachment_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("://github.com/user-attachments/assets/")
        || lower.contains("://user-images.githubusercontent.com/")
        || lower.contains("://private-user-images.githubusercontent.com/")
}

fn media_kind_for_url(url: &str) -> Option<MediaKind> {
    let trimmed = url.trim_end_matches(['.', ',', ';', '!', '?', '"', '\'', ')']);
    let trimmed = trimmed.split_once('#').map_or(trimmed, |(base, _)| base);
    let trimmed = trimmed.split_once('?').map_or(trimmed, |(base, _)| base);
    let trimmed = trimmed.to_ascii_lowercase();

    if ["png", "jpg", "jpeg", "gif", "webp"]
        .iter()
        .any(|ext| trimmed.ends_with(&format!(".{ext}")))
    {
        return Some(MediaKind::Image);
    }
    if ["mp4", "mov", "webm"]
        .iter()
        .any(|ext| trimmed.ends_with(&format!(".{ext}")))
    {
        return Some(MediaKind::Video);
    }
    if is_github_attachment_url(&trimmed) {
        return Some(MediaKind::Image);
    }
    None
}

fn raw_media_url_ranges(text: &str) -> Vec<(Range<usize>, &str, MediaKind)> {
    let mut found = Vec::new();
    for (start, _) in text.match_indices("https://") {
        let rest = &text[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || ['(', ')', '<', '>'].contains(&c))
            .map_or(text.len(), |idx| start + idx);
        let candidate = &text[start..end];
        let trimmed = candidate.trim_end_matches(['.', ',', ';', '!', '?', '"', '\'', ')']);
        let Some(kind) = media_kind_for_url(trimmed) else {
            continue;
        };
        found.push((start..start + trimmed.len(), trimmed, kind));
    }
    found
}

fn markdown_image(alt: &str, url: &str) -> String {
    let escaped_alt = alt
        .replace(['\r', '\n'], " ")
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('|', "\\|");
    let escaped_url = url
        .trim()
        .replace('<', "%3C")
        .replace('>', "%3E")
        .replace(' ', "%20")
        .replace('|', "\\|");
    format!("![{escaped_alt}](<{escaped_url}>)")
}

fn inline_video_fallback(label: &str, url: &str) -> String {
    let url = url.trim().replace('|', "\\|");
    let label = label.replace(['\r', '\n'], " ").trim().replace('|', "\\|");
    let code = inline_code_span(&url);
    if label.is_empty() || label == url {
        code
    } else {
        format!("{label} {code}")
    }
}

fn inline_code_span(content: &str) -> String {
    let max_ticks = content.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(max_ticks + 1);
    let needs_pad = content.starts_with('`') || content.ends_with('`');
    if needs_pad {
        format!("{fence} {content} {fence}")
    } else {
        format!("{fence}{content}{fence}")
    }
}

fn html_attr_escape(value: &str) -> String {
    value
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn html_img_tag(alt: &str, url: &str) -> String {
    let src = html_attr_escape(url.trim());
    if alt.is_empty() {
        format!("<img src=\"{src}\" />")
    } else {
        let alt = html_attr_escape(alt);
        format!("<img alt=\"{alt}\" src=\"{src}\" />")
    }
}

fn html_video_tag(alt: &str, url: &str) -> String {
    let src = html_attr_escape(url.trim());
    if alt.is_empty() {
        format!("<video src=\"{src}\"></video>")
    } else {
        let alt = html_attr_escape(alt);
        format!("<video alt=\"{alt}\" src=\"{src}\"></video>")
    }
}

fn html_block_img(markdown: &str, range: &Range<usize>, alt: &str, url: &str) -> String {
    let tag = html_img_tag(alt, url);
    wrap_html_block_if_needed(markdown, range, &tag)
}

fn html_block_video(markdown: &str, range: &Range<usize>, alt: &str, url: &str) -> String {
    let tag = html_video_tag(alt, url);
    wrap_html_block_if_needed(markdown, range, &tag)
}

fn wrap_html_block_if_needed(markdown: &str, range: &Range<usize>, tag: &str) -> String {
    let before = &markdown[..range.start];
    let after = &markdown[range.end..];
    let line_start = before.rfind('\n').map_or(0, |idx| idx + 1);
    let line_end = after
        .find('\n')
        .map_or(markdown.len(), |idx| range.end + idx);
    let has_before_on_line = !markdown[line_start..range.start].trim().is_empty();
    let has_after_on_line = !markdown[range.end..line_end].trim().is_empty();
    let prefix = if has_before_on_line { "\n\n" } else { "" };
    let suffix = if has_after_on_line { "\n\n" } else { "" };
    format!("{prefix}{tag}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_non_table_markdown_unchanged() {
        let md = "Hello\n\n<img width=\"400\" src=\"https://example.com/a.png\" />\n\nhttps://github.com/user-attachments/assets/123\n";
        assert_eq!(normalize_table_media(md), md);
    }

    #[test]
    fn preserves_inline_code_and_comments_inside_markdown_tables() {
        let md = concat!(
            "| Col |\n",
            "| --- |\n",
            "| `<img src=\"https://example.com/a.png\" />` |\n",
            "| <!-- <img src=\"https://example.com/b.png\" /> --> |\n",
        );
        assert_eq!(normalize_table_media(md), md);
    }

    #[test]
    fn ignores_data_src_and_decodes_html_entities_in_img_attributes() {
        let md = concat!(
            "| Preview |\n",
            "| --- |\n",
            "| <img data-src=\"https://wrong.test/x.png\" alt=\"A &amp; B [1]\" src=\"https://example.com/img.png?a=1&amp;b=2\" /> |\n",
        );
        assert_eq!(
            normalize_table_media(md),
            concat!(
                "| Preview |\n",
                "| --- |\n",
                "| ![A & B \\[1\\]](<https://example.com/img.png?a=1&b=2>) |\n",
            )
        );
    }

    #[test]
    fn preserves_non_media_link_wrapping_html_img_in_table_cell() {
        let md = concat!(
            "| Badge |\n",
            "| --- |\n",
            "| [<img src=\"https://example.com/badge.png\" alt=\"CI\" />](https://example.com/runs/1) |\n",
        );
        assert_eq!(
            normalize_table_media(md),
            concat!(
                "| Badge |\n",
                "| --- |\n",
                "| [![CI](<https://example.com/badge.png>)](https://example.com/runs/1) |\n",
            )
        );
    }

    #[test]
    fn keeps_video_urls_inside_markdown_table_cells() {
        let md = concat!(
            "| Demo |\n",
            "| --- |\n",
            "| <video src=\"https://example.com/demo.mp4\" alt=\"Walkthrough\"></video> |\n",
            "| https://example.com/clip.webm |\n",
            "| [Clip](https://example.com/clip.mov) |\n",
        );
        assert_eq!(
            normalize_table_media(md),
            concat!(
                "| Demo |\n",
                "| --- |\n",
                "| Walkthrough `https://example.com/demo.mp4`</video> |\n",
                "| `https://example.com/clip.webm` |\n",
                "| Clip `https://example.com/clip.mov` |\n",
            )
        );
    }
}
