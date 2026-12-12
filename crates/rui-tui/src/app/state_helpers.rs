use super::*;

/// Parse PR URL / shorthand input into (owner, repo, number).
///
/// Supported formats:
/// - `https://github.com/owner/repo/pull/123`
/// - `owner/repo#123`
/// - `#123` (uses local owner/repo)
/// - `123` (uses local owner/repo)
pub fn parse_pr_url_input(
    input: &str,
    local_owner: &str,
    local_repo: &str,
) -> Option<(String, String, u64)> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    if let Some(rest) = input
        .strip_prefix("https://github.com/")
        .or_else(|| input.strip_prefix("http://github.com/"))
    {
        let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
        if parts.len() >= 4 && parts[2] == "pull" {
            let number = parts[3].parse::<u64>().ok().filter(|&n| n > 0)?;
            return Some((parts[0].to_string(), parts[1].to_string(), number));
        }
        return None;
    }

    if let Some((repo_part, num_str)) = input.split_once('#') {
        if let Some((owner, repo)) = repo_part.split_once('/') {
            let number = num_str.parse::<u64>().ok().filter(|&n| n > 0)?;
            return Some((owner.to_string(), repo.to_string(), number));
        }
        if local_owner.is_empty() || local_repo.is_empty() {
            return None;
        }
        let number = num_str.parse::<u64>().ok().filter(|&n| n > 0)?;
        if rui_core::types::is_org_wide(local_repo) {
            if repo_part.is_empty() {
                return None;
            }
            return Some((local_owner.to_string(), repo_part.to_string(), number));
        }
        return Some((local_owner.to_string(), local_repo.to_string(), number));
    }

    if local_owner.is_empty() || local_repo.is_empty() || rui_core::types::is_org_wide(local_repo) {
        return None;
    }
    let number = input.parse::<u64>().ok().filter(|&n| n > 0)?;
    Some((local_owner.to_string(), local_repo.to_string(), number))
}

pub(super) fn cycle_snippet(ta: &mut TextArea<'static>, prefixes: &[&str], reverse: bool) {
    if prefixes.is_empty() {
        return;
    }
    let text = textarea_text(ta);
    let current_idx = prefixes.iter().position(|p| text.starts_with(p));

    let next_idx = match current_idx {
        Some(idx) => {
            if reverse {
                if idx == 0 {
                    prefixes.len() - 1
                } else {
                    idx - 1
                }
            } else {
                (idx + 1) % prefixes.len()
            }
        }
        None => {
            if text.is_empty() || ta.cursor() == (0, 0) {
                0
            } else {
                return;
            }
        }
    };

    let old_prefix_len = current_idx.map(|i| prefixes[i].len()).unwrap_or(0);
    let new_prefix = prefixes[next_idx];
    let new_text = format!("{}{}", new_prefix, &text[old_prefix_len..]);
    textarea_set(ta, &new_text);
    ta.move_cursor(tui_textarea::CursorMove::Jump(
        0,
        new_prefix.chars().count() as u16,
    ));
}

pub(super) fn cycle_messages(ta: &mut TextArea<'static>, messages: &[&str], reverse: bool) {
    if messages.is_empty() {
        return;
    }
    let text = textarea_text(ta);
    let current_idx = messages.iter().position(|m| text == *m);

    let next_idx = match current_idx {
        Some(idx) => {
            if reverse {
                if idx == 0 {
                    messages.len() - 1
                } else {
                    idx - 1
                }
            } else {
                (idx + 1) % messages.len()
            }
        }
        None => {
            if text.is_empty() {
                0
            } else {
                return;
            }
        }
    };

    textarea_set(ta, messages[next_idx]);
}

pub(super) fn build_comment_id_index(
    diff_comments: &HashMap<String, Vec<CommentThread>>,
) -> HashMap<u64, (String, usize)> {
    let mut index = HashMap::new();
    for (path, threads) in diff_comments {
        for (thread_idx, thread) in threads.iter().enumerate() {
            for comment in &thread.comments {
                index.insert(comment.id, (path.clone(), thread_idx));
            }
        }
    }
    index
}

pub(super) fn apply_file_flags(
    files: &mut [DiffFile],
    generated_patterns: &[(String, bool)],
    documentation_patterns: &[(String, bool)],
    auto_generated: &[String],
    test_patterns: &[String],
) {
    for file in files {
        file.generated = file.generated
            || github::client::is_generated_by_attrs(&file.path, generated_patterns)
            || github::client::is_generated_path(&file.path, auto_generated);
        file.documentation = file.documentation
            || github::client::is_documentation_by_attrs(&file.path, documentation_patterns);
        file.is_test = crate::types::is_test_path(&file.path, test_patterns);
    }
}

pub(super) fn select_editor_root_path(
    local_mode: bool,
    base_side: bool,
    _side: &str,
    local_root: &std::path::Path,
    worktree_path: Option<&std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    if local_mode || base_side {
        Some(local_root.to_path_buf())
    } else {
        worktree_path.cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CommentThread, ReviewComment};

    fn make_comment(id: u64) -> ReviewComment {
        ReviewComment {
            is_minimized: false,
            id,
            node_id: String::new(),
            html_url: String::new(),
            review_id: None,
            author: String::new(),
            body: String::new(),
            created_at: String::new(),
            path: String::new(),
            line: None,
            original_line: None,
            side: String::new(),
            reactions: std::collections::HashMap::new(),
        }
    }

    fn make_thread(comment_ids: &[u64]) -> CommentThread {
        CommentThread {
            node_id: String::new(),
            path: String::new(),
            line: None,
            original_line: None,
            side: String::new(),
            comments: comment_ids.iter().map(|&id| make_comment(id)).collect(),
            is_resolved: false,
            is_outdated: false,
        }
    }

    #[test]
    fn build_comment_id_index_maps_each_comment_to_its_thread() {
        let cases = [
            (HashMap::new(), Vec::<(u64, (&str, usize))>::new()),
            (
                HashMap::from([("src/main.rs".to_string(), vec![make_thread(&[100, 101])])]),
                vec![(100, ("src/main.rs", 0)), (101, ("src/main.rs", 0))],
            ),
            (
                HashMap::from([
                    (
                        "src/a.rs".to_string(),
                        vec![make_thread(&[10, 11]), make_thread(&[20])],
                    ),
                    ("src/b.rs".to_string(), vec![make_thread(&[30])]),
                ]),
                vec![
                    (10, ("src/a.rs", 0)),
                    (11, ("src/a.rs", 0)),
                    (20, ("src/a.rs", 1)),
                    (30, ("src/b.rs", 0)),
                ],
            ),
        ];

        for (comments, expected) in cases {
            let index = build_comment_id_index(&comments);
            assert_eq!(index.len(), expected.len());
            for (comment_id, (path, thread_idx)) in expected {
                assert_eq!(
                    index.get(&comment_id),
                    Some(&(path.to_string(), thread_idx))
                );
            }
        }
    }

    #[test]
    fn lookup_with_index_finds_correct_thread() {
        let mut comments = HashMap::new();
        let thread_a = make_thread(&[10, 11]);
        let thread_b = make_thread(&[20]);
        comments.insert("src/a.rs".to_string(), vec![thread_a, thread_b]);

        let index = build_comment_id_index(&comments);

        let (path, thread_idx) = index.get(&20).unwrap();
        let thread = &comments[path][*thread_idx];
        assert_eq!(thread.comments.len(), 1);
        assert_eq!(thread.comments[0].id, 20);

        let (path, thread_idx) = index.get(&11).unwrap();
        let thread = &comments[path][*thread_idx];
        assert_eq!(thread.comments.len(), 2);
        assert!(thread.comments.iter().any(|c| c.id == 11));
    }

    #[test]
    fn lookup_missing_comment_returns_none() {
        let mut comments = HashMap::new();
        comments.insert("src/a.rs".to_string(), vec![make_thread(&[10])]);
        let index = build_comment_id_index(&comments);
        assert!(!index.contains_key(&999));
    }

    #[test]
    fn select_editor_root_path_chooses_expected_root() {
        let local_root = std::path::PathBuf::from("/repo/main");
        let worktree = std::path::PathBuf::from("/repo/worktree/pr-123");
        let cases = [
            (
                false,
                false,
                "LEFT",
                Some(&worktree),
                Some(worktree.clone()),
            ),
            (
                false,
                true,
                "RIGHT",
                Some(&worktree),
                Some(local_root.clone()),
            ),
            (true, false, "RIGHT", None, Some(local_root.clone())),
        ];

        for (local_mode, uppercase, side, worktree, expected) in cases {
            let selected =
                select_editor_root_path(local_mode, uppercase, side, &local_root, worktree);
            assert_eq!(selected, expected);
        }
    }

    const TEST_PREFIXES: &[&str] = &["[nit] ", "[suggestion] ", "[praise] "];
    const TEST_MESSAGES: &[&str] = &["thanks :pray:", ":pray:", "ty!"];

    fn make_ta(text: &str) -> TextArea<'static> {
        let mut ta = TextArea::new(vec![text.to_string()]);
        ta.move_cursor(tui_textarea::CursorMove::End);
        ta
    }

    #[test]
    fn cycle_helpers_follow_expected_sequences() {
        let mut snippet_empty = TextArea::default();
        cycle_snippet(&mut snippet_empty, TEST_PREFIXES, false);
        assert_eq!(textarea_text(&snippet_empty), "[nit] ");

        let mut snippet_forward = make_ta("[nit] ");
        cycle_snippet(&mut snippet_forward, TEST_PREFIXES, false);
        assert_eq!(textarea_text(&snippet_forward), "[suggestion] ");

        let mut snippet_reverse = make_ta("[nit] ");
        cycle_snippet(&mut snippet_reverse, TEST_PREFIXES, true);
        assert_eq!(textarea_text(&snippet_reverse), "[praise] ");

        let mut snippet_body = make_ta("[nit] fix this");
        snippet_body.move_cursor(tui_textarea::CursorMove::Jump(0, "[nit] ".len() as u16));
        cycle_snippet(&mut snippet_body, TEST_PREFIXES, false);
        assert_eq!(textarea_text(&snippet_body), "[suggestion] fix this");

        let mut message_empty = TextArea::default();
        cycle_messages(&mut message_empty, TEST_MESSAGES, false);
        assert_eq!(textarea_text(&message_empty), "thanks :pray:");

        let mut message_forward = make_ta("thanks :pray:");
        cycle_messages(&mut message_forward, TEST_MESSAGES, false);
        assert_eq!(textarea_text(&message_forward), ":pray:");

        let mut message_reverse = make_ta("thanks :pray:");
        cycle_messages(&mut message_reverse, TEST_MESSAGES, true);
        assert_eq!(textarea_text(&message_reverse), "ty!");

        let mut custom_message = make_ta("custom message");
        cycle_messages(&mut custom_message, TEST_MESSAGES, false);
        assert_eq!(textarea_text(&custom_message), "custom message");
    }

    #[test]
    fn parse_pr_url_input_resolves_repo_hash_number_against_the_org_in_org_wide_mode() {
        let org = rui_core::types::ORG_WIDE_REPO;
        assert_eq!(
            parse_pr_url_input("api#12", "acme", org),
            Some(("acme".to_string(), "api".to_string(), 12))
        );
        assert_eq!(parse_pr_url_input("12", "acme", org), None);
        assert_eq!(parse_pr_url_input("#12", "acme", org), None);
        assert_eq!(
            parse_pr_url_input("https://github.com/acme/web/pull/3", "acme", org),
            Some(("acme".to_string(), "web".to_string(), 3))
        );
    }

    #[test]
    fn parse_pr_url_input_supports_expected_formats() {
        let cases = [
            (
                "https://github.com/owner/repo/pull/123",
                Some(("owner", "repo", 123)),
            ),
            (
                "https://github.com/owner/repo/pull/123/",
                Some(("owner", "repo", 123)),
            ),
            ("owner/repo#42", Some(("owner", "repo", 42))),
            ("#99", Some(("local_owner", "local_repo", 99))),
            ("456", Some(("local_owner", "local_repo", 456))),
            ("", None),
            ("not a url", None),
            ("#0", None),
            ("0", None),
            ("#abc", None),
        ];

        for (input, expected) in cases {
            let expected =
                expected.map(|(owner, repo, number)| (owner.to_string(), repo.to_string(), number));
            assert_eq!(
                parse_pr_url_input(input, "local_owner", "local_repo"),
                expected
            );
        }
    }

    #[test]
    fn parse_pr_url_input_requires_local_repo_for_shorthand() {
        assert_eq!(
            parse_pr_url_input("https://github.com/owner/repo/pull/123", "", ""),
            Some(("owner".to_string(), "repo".to_string(), 123))
        );
        assert_eq!(
            parse_pr_url_input("owner/repo#42", "", ""),
            Some(("owner".to_string(), "repo".to_string(), 42))
        );
        assert_eq!(parse_pr_url_input("#99", "", ""), None);
        assert_eq!(parse_pr_url_input("456", "", ""), None);
    }

    #[test]
    fn apply_file_flags_applies_custom_test_patterns_and_negation() {
        let mut files = vec![
            DiffFile::from_status("qa/smoke.rs", "modified"),
            DiffFile::from_status("tests/helper.rs", "modified"),
            DiffFile::from_status("tests/unit.rs", "modified"),
        ];
        apply_file_flags(
            &mut files,
            &[],
            &[],
            &[],
            &["qa/**".to_string(), "!tests/helper.rs".to_string()],
        );
        assert!(files[0].is_test);
        assert!(!files[1].is_test);
        assert!(files[2].is_test);
    }
}
