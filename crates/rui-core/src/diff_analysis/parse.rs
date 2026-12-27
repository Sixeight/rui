use super::diff::{DiffFile, DiffHunk, DiffLine};

#[cfg(test)]
#[path = "parse_bench.rs"]
mod bench;

#[cfg(test)]
#[path = "parse_regression_tests.rs"]
mod regression_tests;

pub fn is_test_file(path: &str) -> bool {
    // Directory-based detection
    for part in path.split('/') {
        if matches!(
            part,
            "tests"
                | "test"
                | "__tests__"
                | "spec"
                | "testdata"
                | "test_data"
                | "__snapshots__"
                | "__mocks__"
                | "fixtures"
                | "test_fixtures"
                | "testing"
                | "e2e"
                | "integration"
                | "cypress"
                | "playwright"
        ) {
            return true;
        }
    }

    let basename = path.rsplit('/').next().unwrap_or(path);
    let lower = basename.to_lowercase();

    // Underscore convention: foo_test.go, bar_spec.rb
    if lower.contains("_test.") || lower.contains("_spec.") {
        return true;
    }

    // Dot convention: foo.test.ts, bar.spec.js, baz.play.ts, etc.
    if lower.contains(".test.")
        || lower.contains(".spec.")
        || lower.contains(".play.")
        || lower.contains(".e2e.")
        || lower.contains(".cy.")
        || lower.contains(".stories.")
        || lower.contains(".story.")
        || lower.contains(".mock.")
        || lower.contains(".stub.")
        || lower.contains(".fake.")
        || lower.contains(".fixture.")
    {
        return true;
    }

    // Snapshot files
    if lower.ends_with(".snap") || lower.ends_with(".snapshot") {
        return true;
    }

    // Prefix convention: test_foo.py
    if lower.starts_with("test_") {
        return true;
    }

    // Python test helpers
    if lower == "conftest.py" {
        return true;
    }

    // Java/Kotlin/Scala suffix convention
    if basename.ends_with("Test.java")
        || basename.ends_with("Test.kt")
        || basename.ends_with("Tests.java")
        || basename.ends_with("Tests.kt")
        || basename.ends_with("Spec.java")
        || basename.ends_with("Spec.kt")
        || basename.ends_with("Spec.scala")
        || basename.ends_with("Suite.scala")
        || basename.ends_with("Test.scala")
    {
        return true;
    }

    false
}

pub(crate) fn path_pattern_matches(pattern: &str, path: &str) -> bool {
    if glob_match::glob_match(pattern, path) {
        return true;
    }
    // Patterns without '/' match anywhere in the path (like gitignore/.gitattributes)
    if !pattern.contains('/') {
        let prefixed = format!("**/{pattern}");
        if glob_match::glob_match(&prefixed, path) {
            return true;
        }
    }
    // "dir/" means everything under that directory
    pattern.ends_with('/') && glob_match::glob_match(&format!("{pattern}**"), path)
}

/// Classify a path as a test file using built-in heuristics followed by custom
/// glob patterns. Leading `!` negates a match; later patterns win.
pub fn is_test_path(path: &str, patterns: &[String]) -> bool {
    let mut matched = is_test_file(path);
    for raw in patterns {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (negated, pattern) = match trimmed.strip_prefix('!') {
            Some(rest) if !rest.is_empty() => (true, rest),
            Some(_) => continue,
            None => (false, trimmed),
        };
        if path_pattern_matches(pattern, path) {
            matched = !negated;
        }
    }
    matched
}

pub fn replace_tabs(s: &str) -> String {
    if s.contains('\t') {
        s.replace('\t', "    ")
    } else {
        s.to_string()
    }
}

fn normalize_whitespace(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut in_space = true;
    for c in s.chars() {
        if c.is_whitespace() {
            if !in_space && !result.is_empty() {
                result.push(' ');
                in_space = true;
            }
        } else {
            result.push(c);
            in_space = false;
        }
    }
    if result.ends_with(' ') {
        result.pop();
    }
    result
}

/// Parse hunk header counts: returns (old_count, new_count).
/// e.g. "@@ -1,10 +1,20 @@" → Some((10, 20))
pub fn parse_hunk_counts(header: &str) -> Option<(usize, usize)> {
    let header = header.strip_prefix("@@ ")?;
    let mut parts = header.splitn(3, ' ');
    let old_count = parts
        .next()?
        .strip_prefix('-')?
        .split(',')
        .nth(1)
        .unwrap_or("1")
        .parse::<usize>()
        .ok()?;
    let new_count = parts
        .next()?
        .strip_prefix('+')?
        .split(',')
        .nth(1)
        .and_then(|s| s.split(' ').next())
        .unwrap_or("1")
        .parse::<usize>()
        .ok()?;
    Some((old_count, new_count))
}

pub fn parse_hunk_header(header: &str) -> Option<(u64, u64)> {
    let header = header.strip_prefix("@@ ")?;
    let mut parts = header.splitn(3, ' ');
    let old_start = parts
        .next()?
        .strip_prefix('-')?
        .split(',')
        .next()?
        .parse::<u64>()
        .ok()?;
    let new_start = parts
        .next()?
        .strip_prefix('+')?
        .split(',')
        .next()?
        .parse::<u64>()
        .ok()?;
    Some((old_start, new_start))
}

pub fn parse_git_diff(diff_text: &str) -> Vec<DiffFile> {
    let mut files = Vec::new();
    let mut start = 0;
    let boundaries = diff_text
        .match_indices("\ndiff --git ")
        .map(|(index, _)| index + 1)
        .chain(std::iter::once(diff_text.len()));

    for end in boundaries {
        let section = &diff_text[start..end];
        start = end;
        let mut lines = section.lines();
        let Some(line) = lines.next() else {
            continue;
        };
        if !line.starts_with("diff --git ") {
            continue;
        }
        let path = line.rsplit(" b/").next().unwrap_or(line);
        let mut status = "modified";
        let mut first_hunk = None;
        for line in lines.by_ref() {
            if line.starts_with("new file") {
                status = "added";
            } else if line.starts_with("deleted file") {
                status = "removed";
            } else if line.starts_with("rename from") || line.starts_with("rename to") {
                status = "renamed";
            } else if line.starts_with("@@") {
                first_hunk = Some(line);
                break;
            }
        }
        let Some(first_hunk) = first_hunk else {
            files.push(DiffFile::from_status(path, status));
            continue;
        };
        let mut patch_lines = std::iter::once(first_hunk).chain(lines).peekable();
        let patch = std::iter::from_fn(|| {
            let line = patch_lines.next()?;
            if line.is_empty() && patch_lines.peek().is_none() {
                return None;
            }
            Some(match line.strip_suffix('\r') {
                Some(content) if patch_lines.peek().is_some() => content,
                _ => line,
            })
        });
        let mut file = DiffFile::from_patch_lines(path, patch, "modified", None, None);
        if status != "modified" {
            file.status.clear();
            file.status.push_str(status);
        }
        files.push(file);
    }

    files
}

pub fn filter_whitespace_hunks(hunks: &[DiffHunk]) -> Vec<DiffHunk> {
    hunks
        .iter()
        .filter_map(|hunk| {
            let mut new_lines = Vec::new();
            let mut removed: Vec<&str> = Vec::new();
            let mut added: Vec<&str> = Vec::new();

            for line in &hunk.lines {
                match line {
                    DiffLine::Removed(s) => {
                        if !added.is_empty() {
                            flush_ws_pair(&mut new_lines, &mut removed, &mut added);
                        }
                        removed.push(s);
                    }
                    DiffLine::Added(s) => {
                        added.push(s);
                    }
                    other => {
                        flush_ws_pair(&mut new_lines, &mut removed, &mut added);
                        new_lines.push(other.clone());
                    }
                }
            }
            flush_ws_pair(&mut new_lines, &mut removed, &mut added);

            let has_changes = new_lines
                .iter()
                .any(|l| matches!(l, DiffLine::Added(_) | DiffLine::Removed(_)));
            if has_changes {
                Some(DiffHunk {
                    header: hunk.header.clone(),
                    lines: new_lines,
                })
            } else {
                None
            }
        })
        .collect()
}

pub fn hunk_change_counts(hunk: &DiffHunk) -> (usize, usize) {
    let added = hunk
        .lines
        .iter()
        .filter(|l| matches!(l, DiffLine::Added(_)))
        .count();
    let removed = hunk
        .lines
        .iter()
        .filter(|l| matches!(l, DiffLine::Removed(_)))
        .count();
    (added, removed)
}

pub fn hunk_change_counts_ignoring_whitespace(hunk: &DiffHunk) -> (usize, usize) {
    filter_whitespace_hunks(std::slice::from_ref(hunk))
        .first()
        .map(hunk_change_counts)
        .unwrap_or((0, 0))
}

fn flush_ws_pair(lines: &mut Vec<DiffLine>, removed: &mut Vec<&str>, added: &mut Vec<&str>) {
    if removed.is_empty() && added.is_empty() {
        return;
    }

    if removed.is_empty() {
        for s in added.drain(..) {
            lines.push(DiffLine::Added(s.to_string()));
        }
        return;
    }
    if added.is_empty() {
        for s in removed.drain(..) {
            lines.push(DiffLine::Removed(s.to_string()));
        }
        return;
    }

    // Simple 1:1 comparison: pair removed[i] with added[i] and compare
    // normalized whitespace. This is more predictable than using a diff
    // algorithm, which can produce unexpected matches when many lines
    // have the same normalized content.
    let common = removed.len().min(added.len());
    for i in 0..common {
        let rem_norm = normalize_whitespace(removed[i]);
        let add_norm = normalize_whitespace(added[i]);
        if rem_norm == add_norm {
            // Content matches ignoring whitespace → indent-only change
            lines.push(DiffLine::Context(added[i].to_string()));
        } else {
            lines.push(DiffLine::Removed(removed[i].to_string()));
            lines.push(DiffLine::Added(added[i].to_string()));
        }
    }
    for line in &removed[common..] {
        lines.push(DiffLine::Removed(line.to_string()));
    }
    for line in &added[common..] {
        lines.push(DiffLine::Added(line.to_string()));
    }

    removed.clear();
    added.clear();
}

#[cfg(test)]
mod tests {
    use super::super::diff::{DiffHunk, DiffLine};
    use super::*;

    #[test]
    fn test_is_test_file_recognizes_commonjs_test_suffix() {
        assert!(is_test_file("src/check-reviews_test.cjs"));
        assert!(is_test_file(".github/scripts/check-reviews_test.cjs"));
        assert!(!is_test_file("src/check-reviews.cjs"));
    }

    #[test]
    fn is_test_path_applies_custom_globs_on_top_of_builtins() {
        let patterns: Vec<String> = vec![
            "qa/".into(),
            "*_harness.rs".into(),
            "**/verification/*.ts".into(),
        ];

        assert!(is_test_path("tests/unit.rs", &patterns));
        assert!(is_test_path("qa/smoke.rs", &patterns));
        assert!(is_test_path("qa/deep/smoke.rs", &patterns));
        assert!(is_test_path("src/api_harness.rs", &patterns));
        assert!(is_test_path("apps/web/verification/login.ts", &patterns));
        assert!(!is_test_path("src/api.rs", &patterns));
    }

    #[test]
    fn is_test_path_supports_negation_and_last_match_wins() {
        let patterns: Vec<String> = vec![
            "qa/**".into(),
            "!qa/shared/**".into(),
            "qa/shared/smoke.rs".into(),
            "!src/fixtures/**".into(),
            "   ".into(),
            "!".into(),
        ];

        assert!(is_test_path("qa/login.rs", &patterns));
        assert!(!is_test_path("qa/shared/helper.rs", &patterns));
        assert!(is_test_path("qa/shared/smoke.rs", &patterns));
        assert!(!is_test_path("src/fixtures/seed.rs", &patterns));
        assert!(is_test_path("other/fixtures/seed.rs", &patterns));
    }

    #[test]
    fn test_normalize_whitespace_tabs() {
        // Tab-aligned Go struct fields after replace_tabs
        assert_eq!(
            normalize_whitespace("    Name        string"),
            "Name string"
        );
        assert_eq!(normalize_whitespace("    Name    string"), "Name string");
    }

    #[test]
    fn test_normalize_whitespace_mixed() {
        assert_eq!(normalize_whitespace("  hello   world  "), "hello world");
        assert_eq!(normalize_whitespace("\thello\t\tworld\t"), "hello world");
        assert_eq!(normalize_whitespace(""), "");
        assert_eq!(normalize_whitespace("   "), "");
    }

    #[test]
    fn test_filter_whitespace_hunks_gofmt_alignment() {
        // Simulate gofmt realignment: tabs already replaced by replace_tabs
        let hunks = vec![DiffHunk {
            header: "@@ -1,4 +1,4 @@".to_string(),
            lines: vec![
                DiffLine::Removed("    Name        string".to_string()),
                DiffLine::Removed("    Age         int".to_string()),
                DiffLine::Added("    Name    string".to_string()),
                DiffLine::Added("    Age     int".to_string()),
            ],
        }];

        let filtered = filter_whitespace_hunks(&hunks);
        // All lines are whitespace-only changes → hunk should be dropped entirely
        assert!(
            filtered.is_empty(),
            "Expected empty hunks for whitespace-only changes, got {} hunks with lines: {:?}",
            filtered.len(),
            filtered.first().map(|h| &h.lines),
        );
    }

    #[test]
    fn test_hunk_change_counts_ignoring_whitespace_returns_zero_for_whitespace_only_hunk() {
        let hunk = DiffHunk {
            header: "@@ -1,1 +1,1 @@".to_string(),
            lines: vec![
                DiffLine::Removed("    let value = 1;".to_string()),
                DiffLine::Added("let value = 1;".to_string()),
            ],
        };

        assert_eq!(hunk_change_counts(&hunk), (1, 1));
        assert_eq!(hunk_change_counts_ignoring_whitespace(&hunk), (0, 0));
    }

    #[test]
    fn test_hunk_change_counts_ignoring_whitespace_keeps_real_changes() {
        let hunk = DiffHunk {
            header: "@@ -1,2 +1,2 @@".to_string(),
            lines: vec![
                DiffLine::Removed("    Name        string".to_string()),
                DiffLine::Removed("    Value       int".to_string()),
                DiffLine::Added("    Name    string".to_string()),
                DiffLine::Added("    Value   bool".to_string()),
            ],
        };

        assert_eq!(hunk_change_counts(&hunk), (2, 2));
        assert_eq!(hunk_change_counts_ignoring_whitespace(&hunk), (1, 1));
    }

    #[test]
    fn test_filter_whitespace_hunks_mixed_changes() {
        let hunks = vec![DiffHunk {
            header: "@@ -1,3 +1,3 @@".to_string(),
            lines: vec![
                DiffLine::Removed("    Name        string".to_string()),
                DiffLine::Removed("    Value       int".to_string()),
                DiffLine::Added("    Name    string".to_string()),
                DiffLine::Added("    Value   bool".to_string()), // real change: int→bool
            ],
        }];

        let filtered = filter_whitespace_hunks(&hunks);
        assert_eq!(filtered.len(), 1);
        let lines = &filtered[0].lines;
        // Name line should be Context (whitespace-only), Value should stay Removed+Added
        let context_count = lines
            .iter()
            .filter(|l| matches!(l, DiffLine::Context(_)))
            .count();
        let change_count = lines
            .iter()
            .filter(|l| matches!(l, DiffLine::Added(_) | DiffLine::Removed(_)))
            .count();
        assert!(
            context_count >= 1,
            "Expected at least 1 context line for whitespace-only Name change, got {context_count}. Lines: {lines:?}"
        );
        assert!(
            change_count >= 2,
            "Expected at least 2 change lines for Value int→bool, got {change_count}. Lines: {lines:?}"
        );
    }

    #[test]
    fn test_filter_whitespace_hunks_unequal_counts() {
        // New field added alongside whitespace realignment
        let hunks = vec![DiffHunk {
            header: "@@ -1,2 +1,3 @@".to_string(),
            lines: vec![
                DiffLine::Removed("    Name        string".to_string()),
                DiffLine::Removed("    Age         int".to_string()),
                DiffLine::Added("    Name    string".to_string()),
                DiffLine::Added("    Age     int".to_string()),
                DiffLine::Added("    Email   string".to_string()),
            ],
        }];

        let filtered = filter_whitespace_hunks(&hunks);
        assert_eq!(filtered.len(), 1);
        let lines = &filtered[0].lines;
        let context_count = lines
            .iter()
            .filter(|l| matches!(l, DiffLine::Context(_)))
            .count();
        let added_count = lines
            .iter()
            .filter(|l| matches!(l, DiffLine::Added(_)))
            .count();
        let removed_count = lines
            .iter()
            .filter(|l| matches!(l, DiffLine::Removed(_)))
            .count();
        assert_eq!(
            context_count, 2,
            "2 whitespace-only lines should become Context"
        );
        assert_eq!(added_count, 1, "1 new line should remain as Added");
        assert_eq!(removed_count, 0, "no lines should remain as Removed");
    }

    #[test]
    fn test_filter_whitespace_hunks_with_go_struct_tags() {
        // Go struct with tags and alignment changes
        let hunks = vec![DiffHunk {
            header: "@@ -1,2 +1,2 @@".to_string(),
            lines: vec![
                DiffLine::Removed("    Name        string    `json:\"name\"`".to_string()),
                DiffLine::Removed("    Age         int       `json:\"age\"`".to_string()),
                DiffLine::Added("    Name    string `json:\"name\"`".to_string()),
                DiffLine::Added("    Age     int    `json:\"age\"`".to_string()),
            ],
        }];

        let filtered = filter_whitespace_hunks(&hunks);
        assert!(
            filtered.is_empty(),
            "Go struct tag alignment changes should be whitespace-only. Lines: {:?}",
            filtered.first().map(|h| &h.lines),
        );
    }

    #[test]
    fn test_filter_whitespace_hunks_blank_vs_whitespace() {
        // Empty line vs whitespace-only line
        let hunks = vec![DiffHunk {
            header: "@@ -1,1 +1,1 @@".to_string(),
            lines: vec![
                DiffLine::Removed("".to_string()),
                DiffLine::Added("    ".to_string()),
            ],
        }];

        let filtered = filter_whitespace_hunks(&hunks);
        assert!(
            filtered.is_empty(),
            "Empty vs whitespace-only should be treated as whitespace change"
        );
    }

    #[test]
    fn test_filter_whitespace_with_context_between() {
        // Context lines between two whitespace-only change blocks
        let hunks = vec![DiffHunk {
            header: "@@ -1,5 +1,5 @@".to_string(),
            lines: vec![
                DiffLine::Removed("    Name        string".to_string()),
                DiffLine::Added("    Name    string".to_string()),
                DiffLine::Context("    // separator".to_string()),
                DiffLine::Removed("    Age         int".to_string()),
                DiffLine::Added("    Age     int".to_string()),
            ],
        }];

        let filtered = filter_whitespace_hunks(&hunks);
        assert!(
            filtered.is_empty(),
            "All whitespace-only changes with context should be dropped"
        );
    }

    #[test]
    fn test_filter_whitespace_real_go_struct_alignment() {
        // Go struct field realignment by gofmt after adding a new field.
        // Tab already replaced by replace_tabs (tab → 4 spaces).
        let hunks = vec![DiffHunk {
            header: "@@ -10,7 +10,8 @@".to_string(),
            lines: vec![
                // 7 removed lines (gofmt alignment with shorter padding)
                DiffLine::Removed("    RequestID    string".to_string()),
                DiffLine::Removed("    Name         string".to_string()),
                DiffLine::Removed("    Category     ItemCategory".to_string()),
                DiffLine::Removed("    Note         string".to_string()),
                DiffLine::Removed("    Comment      string".to_string()),
                DiffLine::Removed("    IsActive     *bool".to_string()),
                DiffLine::Removed("    Regions      []Region".to_string()),
                // 8 added lines (wider padding + 1 new field)
                DiffLine::Added("    RequestID              string".to_string()),
                DiffLine::Added("    Name                   string".to_string()),
                DiffLine::Added("    Category               ItemCategory".to_string()),
                DiffLine::Added("    Note                   string".to_string()),
                DiffLine::Added("    Comment                string".to_string()),
                DiffLine::Added("    IsActive               *bool".to_string()),
                DiffLine::Added("    Regions                []Region".to_string()),
                DiffLine::Added("    ExcludedStaffIDs       []uuid.UUID".to_string()),
            ],
        }];

        let filtered = filter_whitespace_hunks(&hunks);
        // 7 whitespace-only changes should become Context, only the new field should remain
        assert_eq!(filtered.len(), 1, "hunk should remain (has real addition)");
        let lines = &filtered[0].lines;
        let context_count = lines
            .iter()
            .filter(|l| matches!(l, DiffLine::Context(_)))
            .count();
        let added_count = lines
            .iter()
            .filter(|l| matches!(l, DiffLine::Added(_)))
            .count();
        let removed_count = lines
            .iter()
            .filter(|l| matches!(l, DiffLine::Removed(_)))
            .count();
        assert_eq!(
            context_count, 7,
            "7 whitespace-only lines should become Context"
        );
        assert_eq!(added_count, 1, "only the new field should be Added");
        assert_eq!(removed_count, 0, "no lines should remain as Removed");

        // Verify the remaining Added line is the new field
        let added_line = lines
            .iter()
            .find_map(|l| {
                if let DiffLine::Added(s) = l {
                    Some(s.as_str())
                } else {
                    None
                }
            })
            .unwrap();
        assert!(
            added_line.contains("ExcludedStaffIDs"),
            "Added line should be the new field, got: {added_line}"
        );
    }

    #[test]
    fn test_max_line_numbers_single_hunk() {
        let patch = "@@ -10,3 +20,4 @@\n-old1\n-old2\n context\n+new1\n+new2";
        let file = DiffFile::from_patch("test.rs", patch, "modified");
        // old: starts at 10, has 3 lines (2 removed + 1 context) → max old = 10+2 = 12
        // new: starts at 20, has 4 lines (1 context + 2 added) ... wait let's count:
        //   -old1 (removed, old_line only), -old2 (removed, old_line only),
        //   context (both), +new1 (new_line only), +new2 (new_line only)
        // old lines: old1(10), old2(11), context(12) → max_old = 12
        // new lines: context(20), new1(21), new2(22) → max_new = 22
        assert_eq!(file.max_old_line, 12);
        assert_eq!(file.max_new_line, 22);
        assert_eq!(file.max_line(), 22);
    }

    #[test]
    fn test_max_line_numbers_multiple_hunks() {
        let patch = "@@ -1,2 +1,2 @@\n-a\n+b\n context\n@@ -100,2 +200,2 @@\n-x\n+y\n ctx";
        let file = DiffFile::from_patch("test.rs", patch, "modified");
        // Hunk 1: old starts 1, lines: -a(removed), +b(added), context
        //   old: a(1), context(2) → max_old from hunk1 = 2
        //   new: b(1), context(2) → max_new from hunk1 = 2
        // Hunk 2: old starts 100, lines: -x(removed), +y(added), ctx
        //   old: x(100), ctx(101) → max_old from hunk2 = 101
        //   new: y(200), ctx(201) → max_new from hunk2 = 201
        assert_eq!(file.max_old_line, 101);
        assert_eq!(file.max_new_line, 201);
    }

    #[test]
    fn test_max_line_numbers_empty_patch() {
        let file = DiffFile::from_status("test.rs", "added");
        assert_eq!(file.max_old_line, 0);
        assert_eq!(file.max_new_line, 0);
        assert_eq!(file.max_line(), 0);
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn parse_hunk_header_and_counts_roundtrip(
                old_start in 0u64..100_000,
                old_count in 0usize..10_000,
                new_start in 0u64..100_000,
                new_count in 0usize..10_000,
            ) {
                let header = format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@ fn f()");
                prop_assert_eq!(parse_hunk_header(&header), Some((old_start, new_start)));
                prop_assert_eq!(parse_hunk_counts(&header), Some((old_count, new_count)));
            }

            #[test]
            fn from_patch_never_panics_and_counts_match_hunks(
                patch in prop::collection::vec(
                    prop_oneof![
                        Just("@@ -1,2 +1,2 @@".to_string()),
                        Just("\\ No newline at end of file".to_string()),
                        "[-+ ][a-zA-Z0-9_\t\x00-\x1f]{0,24}",
                    ],
                    0..40,
                ),
            ) {
                let joined = patch.join("\n");
                let file = DiffFile::from_patch("src/lib.rs", &joined, "modified");

                let mut added = 0usize;
                let mut removed = 0usize;
                for hunk in &file.hunks {
                    prop_assert!(!hunk.header.contains('\t'));
                    for line in &hunk.lines {
                        let text = match line {
                            DiffLine::Added(s) => {
                                added += 1;
                                s
                            }
                            DiffLine::Removed(s) => {
                                removed += 1;
                                s
                            }
                            DiffLine::Context(s) | DiffLine::Header(s) => s,
                        };
                        prop_assert!(!text.contains('\t'));
                        prop_assert!(!text.chars().any(char::is_control));
                    }
                }
                prop_assert_eq!(file.added, added);
                prop_assert_eq!(file.removed, removed);
                prop_assert_eq!(file.change_count(), added + removed);
            }

            #[test]
            fn filter_whitespace_hunks_is_idempotent_on_canonical_hunks_and_monotone(
                blocks in prop::collection::vec(
                    (
                        prop::collection::vec("[a-zA-Z0-9_ \t]{0,16}", 0..4),
                        prop::collection::vec("[a-zA-Z0-9_ \t]{0,16}", 0..4),
                        "[a-zA-Z0-9_ ]{0,16}",
                    ),
                    1..5,
                ),
            ) {
                let mut lines = Vec::new();
                for (removed, added, ctx) in blocks {
                    for r in removed {
                        lines.push(DiffLine::Removed(r));
                    }
                    for a in added {
                        lines.push(DiffLine::Added(a));
                    }
                    lines.push(DiffLine::Context(ctx));
                }
                let hunks = vec![DiffHunk {
                    header: format!("@@ -1,{} +1,{} @@", lines.len(), lines.len()),
                    lines,
                }];

                let before_changes: usize = hunks
                    .iter()
                    .map(|h| {
                        let (a, r) = hunk_change_counts(h);
                        a + r
                    })
                    .sum();

                let once = filter_whitespace_hunks(&hunks);
                let mut after_changes = 0usize;
                for h in &once {
                    let (a, r) = hunk_change_counts(h);
                    prop_assert!(a + r > 0, "filtered hunks must remain non-empty");
                    after_changes += a + r;
                }
                prop_assert!(after_changes <= before_changes);

                let twice = filter_whitespace_hunks(&once);
                prop_assert_eq!(once, twice);
            }
        }
    }
}
