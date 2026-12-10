use std::collections::HashSet;

pub(crate) type DetailsKey = (u64, usize);

pub(crate) struct Section {
    pub text: String,
    pub toggle: Option<DetailsKey>,
    pub source: std::ops::Range<usize>,
}

#[derive(Clone)]
struct HtmlTag {
    range: std::ops::Range<usize>,
    name: String,
    closing: bool,
    open: bool,
}

fn tags(text: &str) -> Vec<HtmlTag> {
    use pulldown_cmark::{Event, Parser, TagEnd};
    let mut tags = Vec::new();
    let mut in_comment = false;
    for (event, range) in Parser::new(text).into_offset_iter() {
        if !matches!(event, Event::Html(_) | Event::InlineHtml(_)) {
            continue;
        }
        let mut offset = range.start;
        if in_comment {
            if let Some(end) = text[range.clone()].find("-->") {
                offset = range.start + end + 3;
                in_comment = false;
            } else {
                continue;
            }
        }
        while let Some(start) = text[offset..range.end].find('<') {
            let start = offset + start;
            if text[start..range.end].starts_with("<!--") {
                if let Some(end) = text[start + 4..range.end].find("-->") {
                    offset = start + 4 + end + 3;
                } else {
                    in_comment = true;
                    offset = range.end;
                }
                continue;
            }
            let mut quote = None;
            let end = text[start + 1..range.end]
                .char_indices()
                .find_map(|(i, c)| {
                    match (quote, c) {
                        (Some(q), c) if q == c => quote = None,
                        (None, '\'' | '"') => quote = Some(c),
                        (None, '>') => return Some(start + i + 2),
                        _ => {}
                    }
                    None
                });
            let Some(end) = end else { break };
            offset = end;
            let raw = &text[start + 1..end - 1];
            let closing = raw.starts_with('/');
            let raw = raw.strip_prefix('/').unwrap_or(raw);
            let name_end = raw
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(raw.len());
            let name = raw[..name_end].to_ascii_lowercase();
            if name != "details" && name != "summary" {
                continue;
            }
            let attributes = &raw[name_end..];
            let open = has_open_attribute(attributes);
            tags.push(HtmlTag {
                range: start..end,
                name,
                closing,
                open,
            });
        }
    }
    // HTML blocks can contain Markdown code examples that must stay literal.
    let mut masked = text.as_bytes().to_vec();
    for tag in &tags {
        for byte in &mut masked[tag.range.clone()] {
            if *byte != b'\n' && *byte != b'\r' {
                *byte = b'x';
            }
        }
    }
    let masked = String::from_utf8_lossy(&masked);
    let protected: Vec<_> = Parser::new(&masked)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            matches!(event, Event::Code(_) | Event::End(TagEnd::CodeBlock)).then_some(range)
        })
        .collect();
    tags.retain(|tag| {
        !protected
            .iter()
            .any(|range| range.contains(&tag.range.start))
    });
    tags
}

fn has_open_attribute(mut text: &str) -> bool {
    while !text.is_empty() {
        text = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        let end = text
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
            .unwrap_or(text.len());
        if text[..end].eq_ignore_ascii_case("open") {
            return true;
        }
        text = text[end..].trim_start();
        if let Some(value) = text.strip_prefix('=') {
            text = value.trim_start();
            if let Some(quote) = text.chars().next().filter(|c| *c == '\'' || *c == '"') {
                text = &text[1..];
                text = text.find(quote).map_or("", |end| &text[end + 1..]);
            } else {
                text = text
                    .find(char::is_whitespace)
                    .map_or("", |end| &text[end..]);
            }
        } else if end == 0 {
            break;
        }
    }
    false
}

pub(crate) fn sections(text: &str, toggled: &HashSet<DetailsKey>) -> Vec<Section> {
    fn append(
        text: &str,
        tokens: &[HtmlTag],
        start: usize,
        end: usize,
        toggled: &HashSet<DetailsKey>,
        result: &mut Vec<Section>,
    ) {
        let mut cursor = start;
        let mut index = 0;
        while index < tokens.len() {
            let tag = &tokens[index];
            if tag.range.start < cursor
                || tag.range.end > end
                || tag.name != "details"
                || tag.closing
            {
                index += 1;
                continue;
            }
            let mut depth = 1;
            let close = (index + 1..tokens.len()).find(|&i| {
                if tokens[i].name == "details" {
                    if tokens[i].closing {
                        depth -= 1;
                    } else {
                        depth += 1;
                    }
                }
                depth == 0
            });
            let Some(close) = close.filter(|&i| tokens[i].range.end <= end) else {
                index += 1;
                continue;
            };
            if cursor < tag.range.start {
                result.push(Section {
                    text: text[cursor..tag.range.start].to_owned(),
                    toggle: None,
                    source: cursor..tag.range.start,
                });
            }
            let inner = &tokens[index + 1..close];
            let summary = inner
                .first()
                .filter(|t| t.name == "summary" && !t.closing)
                .and_then(|first| {
                    inner
                        .iter()
                        .find(|t| t.name == "summary" && t.closing)
                        .map(|last| (first, last))
                });
            let (label, body_start) =
                summary.map_or(("Details", tag.range.end), |(first, last)| {
                    (
                        text[first.range.end..last.range.start].trim(),
                        last.range.end,
                    )
                });
            let key = (crate::app::hash_str(text), tag.range.start);
            let expanded = tag.open ^ toggled.contains(&key);
            let marker = if expanded { "▼" } else { "▶" };
            result.push(Section {
                text: format!("{marker} {label}  [Enter]"),
                toggle: Some(key),
                source: tag.range.start..body_start,
            });
            if expanded {
                append(
                    text,
                    inner,
                    body_start,
                    tokens[close].range.start,
                    toggled,
                    result,
                );
            }
            cursor = tokens[close].range.end;
            index = close + 1;
        }
        if cursor < end {
            result.push(Section {
                text: text[cursor..end].to_owned(),
                toggle: None,
                source: cursor..end,
            });
        }
    }
    if !text
        .as_bytes()
        .windows(8)
        .any(|tag| tag.eq_ignore_ascii_case(b"<details"))
    {
        return vec![Section {
            text: text.to_owned(),
            toggle: None,
            source: 0..text.len(),
        }];
    }
    let tokens = tags(text);
    let mut result = Vec::new();
    append(text, &tokens, 0, text.len(), toggled, &mut result);
    if result.is_empty() {
        result.push(Section {
            text: text.to_owned(),
            toggle: None,
            source: 0..text.len(),
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_hide_body_and_toggle_independently() {
        let text = "before\n<details><summary>**First**</summary>\nsecret\n</details>\n<details open><summary>Second</summary>\nvisible\n</details>\nafter";
        let closed = sections(text, &HashSet::new());
        assert_eq!(closed.iter().filter(|s| s.toggle.is_some()).count(), 2);
        assert!(!closed.iter().any(|s| s.text.contains("secret")));
        assert!(closed.iter().any(|s| s.text.contains("visible")));
        let key = closed.iter().find_map(|s| s.toggle).unwrap();
        let opened = sections(text, &HashSet::from([key]));
        assert!(opened.iter().any(|s| s.text.contains("secret")));
    }

    #[test]
    fn details_preserve_code_examples_and_normal_markdown() {
        for text in [
            "`<details><summary>Code</summary></details>`",
            "```html\n<details><summary>Code</summary>\n</details>\n```",
            "plain **text**",
            "<!-- <details><summary>hidden</summary>text</details> -->",
            "<!--\n<details><summary>hidden</summary>text</details>\n-->",
        ] {
            let result = sections(text, &HashSet::new());
            assert_eq!(result.len(), 1);
            assert_eq!(result[0].text, text);
            assert!(result[0].toggle.is_none());
        }
    }

    #[test]
    fn details_keep_nested_folds_and_body_markdown() {
        let text = "<details open>\n<summary>Outer</summary>\n- **item**\n<details><summary>Inner</summary>\nsecret\n</details>\n```html\n<details>example</details>\n```\n</details>";
        let result = sections(text, &HashSet::new());
        assert_eq!(result.iter().filter(|s| s.toggle.is_some()).count(), 2);
        assert!(result.iter().any(|s| s.text.contains("- **item**")));
        assert!(
            result
                .iter()
                .any(|s| s.text.contains("<details>example</details>"))
        );
        assert!(!result.iter().any(|s| s.text.contains("secret")));
    }

    #[test]
    fn details_attributes_and_missing_summary_use_html_semantics() {
        let text = "<DETAILS title=\"open > closed\"><SUMMARY>日本語</SUMMARY>hidden</DETAILS>\n<details open=\"false\">body</details>";
        let result = sections(text, &HashSet::new());
        assert!(result[0].text.contains("▶ 日本語"));
        assert!(!result.iter().any(|s| s.text.contains("hidden")));
        assert!(result.iter().any(|s| s.text.contains("▼ Details")));
        assert!(result.iter().any(|s| s.text == "body"));
    }
}
