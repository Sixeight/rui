use similar::{Algorithm, ChangeTag, TextDiffConfig};

pub fn compute_emphasis_ranges(content: &str, paired: &str, is_added: bool) -> Vec<(usize, usize)> {
    let (old, new) = if is_added {
        (paired, content)
    } else {
        (content, paired)
    };
    // Pass 1: token-level diff to identify change groups
    let old_tokens = crate::pipeline::tokenize::tokenize_for_diff(old);
    let new_tokens = crate::pipeline::tokenize::tokenize_for_diff(new);
    let diff = TextDiffConfig::default()
        .algorithm(Algorithm::Patience)
        .diff_slices(&old_tokens, &new_tokens);
    let changes: Vec<_> = diff
        .iter_all_changes()
        .map(|c| (c.tag(), c.value().to_string()))
        .collect();

    let mut ranges = Vec::new();
    let mut pos: usize = 0;
    let mut i = 0;

    while i < changes.len() {
        if changes[i].0 == ChangeTag::Equal {
            pos += changes[i].1.len();
            i += 1;
            continue;
        }

        // Collect consecutive non-equal changes into a replacement group
        let mut our_text = String::new();
        let mut other_text = String::new();
        while i < changes.len() && changes[i].0 != ChangeTag::Equal {
            match (changes[i].0, is_added) {
                (ChangeTag::Insert, true) | (ChangeTag::Delete, false) => {
                    our_text.push_str(&changes[i].1);
                }
                _ => {
                    other_text.push_str(&changes[i].1);
                }
            }
            i += 1;
        }

        if our_text.is_empty() {
            continue;
        }

        if other_text.is_empty() {
            // Pure insertion/deletion with no counterpart — highlight all
            let start = pos;
            pos += our_text.len();
            ranges.push((start, pos));
            continue;
        }

        // Refine single-identifier replacements along snake_case / camelCase boundaries
        // when at least one non-separator sub-word matches.
        let start = pos;
        pos += our_text.len();
        if let Some(sub_ranges) =
            refine_identifier_replacement(start, &our_text, &other_text, is_added)
        {
            ranges.extend(sub_ranges);
        } else {
            ranges.push((start, pos));
        }
    }

    ranges
}

fn is_identifier_token(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn split_identifier_parts(s: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut start = 0usize;

    for idx in 0..chars.len() {
        let (byte_idx, ch) = chars[idx];
        if ch == '_' {
            if byte_idx > start {
                parts.push(&s[start..byte_idx]);
            }
            let next_byte = chars.get(idx + 1).map_or(s.len(), |&(b, _)| b);
            parts.push(&s[byte_idx..next_byte]);
            start = next_byte;
            continue;
        }
        if idx > 0 && byte_idx > start {
            let prev = chars[idx - 1].1;
            let next = chars.get(idx + 1).map(|&(_, c)| c);
            let camel_boundary = (prev.is_lowercase() || prev.is_numeric()) && ch.is_uppercase();
            let acronym_boundary =
                prev.is_uppercase() && ch.is_uppercase() && next.is_some_and(char::is_lowercase);
            if camel_boundary || acronym_boundary {
                parts.push(&s[start..byte_idx]);
                start = byte_idx;
            }
        }
    }
    if start < s.len() {
        parts.push(&s[start..]);
    }
    parts
}

fn refine_identifier_replacement(
    base_offset: usize,
    our_text: &str,
    other_text: &str,
    is_added: bool,
) -> Option<Vec<(usize, usize)>> {
    if !is_identifier_token(our_text) || !is_identifier_token(other_text) {
        return None;
    }
    let (old_text, new_text) = if is_added {
        (other_text, our_text)
    } else {
        (our_text, other_text)
    };
    let old_parts = split_identifier_parts(old_text);
    let new_parts = split_identifier_parts(new_text);
    if old_parts.len() < 2 && new_parts.len() < 2 {
        return None;
    }

    let diff = TextDiffConfig::default()
        .algorithm(Algorithm::Patience)
        .diff_slices(&old_parts, &new_parts);

    let mut matched_word = false;
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut cur = base_offset;

    for change in diff.iter_all_changes() {
        let piece = change.value();
        match change.tag() {
            ChangeTag::Equal => {
                if piece != "_" {
                    matched_word = true;
                }
                cur += piece.len();
            }
            ChangeTag::Insert if is_added => {
                let end = cur + piece.len();
                if let Some(last) = ranges.last_mut()
                    && last.1 == cur
                {
                    last.1 = end;
                } else {
                    ranges.push((cur, end));
                }
                cur = end;
            }
            ChangeTag::Delete if !is_added => {
                let end = cur + piece.len();
                if let Some(last) = ranges.last_mut()
                    && last.1 == cur
                {
                    last.1 = end;
                } else {
                    ranges.push((cur, end));
                }
                cur = end;
            }
            _ => {}
        }
    }

    (matched_word && !ranges.is_empty()).then_some(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_token_diff_narrows_snake_case_identifier_changes() {
        let old = "let x = bg_gutter_added();";
        let new = "let x = bg_gutter_removed();";
        let ranges = compute_emphasis_ranges(new, old, true);
        let highlighted: Vec<&str> = ranges.iter().map(|&(s, e)| &new[s..e]).collect();
        assert_eq!(highlighted, vec!["removed"]);
    }

    #[test]
    fn sub_token_diff_narrows_camel_case_identifier_changes() {
        let old = "renderUnifiedDiff(ctx)";
        let new = "renderSideBySideDiff(ctx)";
        let ranges = compute_emphasis_ranges(new, old, true);
        let highlighted: Vec<&str> = ranges.iter().map(|&(s, e)| &new[s..e]).collect();
        assert_eq!(highlighted, vec!["SideBySide"]);
    }

    #[test]
    fn sub_token_diff_keeps_whole_identifier_when_only_underscore_matches() {
        let old = "get_foo()";
        let new = "set_bar()";
        let ranges = compute_emphasis_ranges(new, old, true);
        let highlighted: Vec<&str> = ranges.iter().map(|&(s, e)| &new[s..e]).collect();
        assert_eq!(highlighted, vec!["set_bar"]);
    }
}
