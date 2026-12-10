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

        // Highlight the entire replacement group at the word level
        let start = pos;
        pos += our_text.len();
        ranges.push((start, pos));
    }

    ranges
}
