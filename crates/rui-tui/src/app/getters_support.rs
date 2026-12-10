pub(super) fn spinner_frame(tick_count: usize) -> &'static str {
    const FRAMES: &[&str] = &["◦", "○", "◎", "●", "◎", "○"];
    FRAMES[(tick_count / 3) % FRAMES.len()]
}

pub(super) fn loading_dots(tick_count: usize) -> &'static str {
    const DOTS: &[&str] = &["   ", ".  ", ".. ", "..."];
    DOTS[(tick_count / 4) % DOTS.len()]
}

pub(super) fn prefixed_completions(
    tag: &str,
    rest: &str,
    candidates: impl Iterator<Item = String>,
) -> Vec<String> {
    let (prefix_part, last_segment) = match rest.rsplit_once(',') {
        Some((prefix, last)) => (Some(prefix), last),
        None => (None, rest),
    };
    let last_lower = last_segment.to_lowercase();
    let mut items: Vec<String> = candidates
        .filter(|name| name.to_lowercase().contains(&last_lower))
        .collect();
    items.sort_by_cached_key(|a| a.to_lowercase());
    items.dedup();
    items
        .into_iter()
        .map(|value| match prefix_part {
            Some(prefix) => format!("{tag}:{prefix},{value}"),
            None => format!("{tag}:{value}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{loading_dots, prefixed_completions, spinner_frame};

    #[test]
    fn spinner_helpers_repeat_stable_sequences() {
        assert_eq!(spinner_frame(0), "◦");
        assert_eq!(spinner_frame(3), "○");
        assert_eq!(loading_dots(0), "   ");
        assert_eq!(loading_dots(4), ".  ");
    }

    #[test]
    fn prefixed_completions_preserves_existing_prefix_list() {
        let completions = prefixed_completions(
            "label",
            "bug,do",
            ["docs".to_string(), "done".to_string(), "bug".to_string()].into_iter(),
        );
        assert_eq!(
            completions,
            vec!["label:bug,docs".to_string(), "label:bug,done".to_string()]
        );
    }
}
