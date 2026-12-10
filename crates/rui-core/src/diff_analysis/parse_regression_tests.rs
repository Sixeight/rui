use super::*;

#[test]
fn parse_git_diff_preserves_file_boundaries_and_statuses() {
    let diff = concat!(
        "diff --git a/src/main.rs b/src/main.rs\n",
        "index 1111111..2222222 100644\n",
        "--- a/src/main.rs\n",
        "+++ b/src/main.rs\n",
        "@@ -1 +1 @@\n",
        "-old\n",
        "+new\n",
        "diff --git a/empty.txt b/empty.txt\n",
        "new file mode 100644\n",
        "index 0000000..e69de29\n",
        "diff --git a/image.png b/image.png\n",
        "index 1111111..2222222 100644\n",
        "Binary files a/image.png and b/image.png differ\n",
        "diff --git a/before.txt b/after.txt\n",
        "similarity index 100%\n",
        "rename from before.txt\n",
        "rename to after.txt\n",
        "diff --git a/added.txt b/added.txt\n",
        "new file mode 100644\n",
        "--- /dev/null\n",
        "+++ b/added.txt\n",
        "@@ -0,0 +1 @@\n",
        "+added\n",
        "diff --git a/deleted.txt b/deleted.txt\n",
        "deleted file mode 100644\n",
        "--- a/deleted.txt\n",
        "+++ /dev/null\n",
        "@@ -1 +0,0 @@\n",
        "-deleted\n",
        "diff --git a/script.sh b/script.sh\n",
        "old mode 100644\n",
        "new mode 100755\n",
    );

    let files = parse_git_diff(diff);

    assert_eq!(
        files
            .iter()
            .map(|file| (file.path.as_str(), file.status.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("src/main.rs", "modified"),
            ("empty.txt", "added"),
            ("image.png", "modified"),
            ("after.txt", "renamed"),
            ("added.txt", "added"),
            ("deleted.txt", "removed"),
            ("script.sh", "modified"),
        ]
    );
    assert_eq!(
        files[0].hunks[0].lines,
        vec![
            DiffLine::Removed("old".to_string()),
            DiffLine::Added("new".to_string()),
        ]
    );
    for index in [1, 2, 3, 6] {
        let file = &files[index];
        assert_eq!(file.hunks.len(), 1);
        assert!(file.hunks[0].header.is_empty());
        assert!(matches!(
            file.hunks[0].lines.as_slice(),
            [DiffLine::Header(_)]
        ));
        assert_eq!((file.added, file.removed), (0, 0));
        assert_eq!((file.max_old_line, file.max_new_line), (0, 0));
        assert!(!file.truncated);
    }
    assert_eq!((files[4].added, files[4].removed), (1, 0));
    assert_eq!((files[5].added, files[5].removed), (0, 1));
    assert_eq!(
        files[4].hunks[0].lines,
        vec![DiffLine::Added("added".to_string())]
    );
    assert_eq!(
        files[5].hunks[0].lines,
        vec![DiffLine::Removed("deleted".to_string())]
    );
}

#[test]
fn parse_git_diff_returns_no_files_for_empty_input() {
    assert!(parse_git_diff("").is_empty());
    assert!(parse_git_diff("\n").is_empty());
}

#[test]
fn parse_git_diff_handles_crlf_tabs_and_missing_final_newline() {
    let diff = concat!(
        "diff --git a/example.txt b/example.txt\r\n",
        "--- a/example.txt\r\n",
        "+++ b/example.txt\r\n",
        "@@ -10,2 +20,2 @@\r\n",
        " \t日本語\r\n",
        "-before\tvalue\r\n",
        "+after\tvalue",
    );

    let files = parse_git_diff(diff);

    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(file.hunks[0].header, "@@ -10,2 +20,2 @@");
    assert_eq!(
        file.hunks[0].lines,
        vec![
            DiffLine::Context("    日本語".to_string()),
            DiffLine::Removed("before    value".to_string()),
            DiffLine::Added("after    value".to_string()),
        ]
    );
    assert_eq!((file.added, file.removed), (1, 1));
    assert_eq!((file.max_old_line, file.max_new_line), (11, 21));
    assert!(!file.truncated);
}

#[test]
fn parse_git_diff_drops_carriage_returns_on_every_line() {
    let diff = concat!(
        "diff --git a/example.txt b/example.txt\n",
        "@@ -1 +1 @@\n",
        "-before\r\r\n",
        "+after\r\r\n",
    );

    let files = parse_git_diff(diff);

    assert_eq!(
        files[0].hunks[0].lines,
        vec![
            DiffLine::Removed("before".to_string()),
            DiffLine::Added("after".to_string()),
        ]
    );
    assert!(!files[0].truncated);
}

#[test]
fn parse_git_diff_discards_trailing_separator_but_preserves_empty_context() {
    let diff = concat!(
        "diff --git a/first.txt b/first.txt\n",
        "@@ -1 +1 @@\n",
        " first\n",
        "\n",
        "diff --git a/second.txt b/second.txt\n",
        "@@ -2,2 +2,2 @@\n",
        " second\n",
        " \n",
        "\n",
    );

    let files = parse_git_diff(diff);

    assert_eq!(files.len(), 2);
    assert_eq!(
        files[0].hunks[0].lines,
        vec![DiffLine::Context("first".to_string())]
    );
    assert_eq!(
        files[1].hunks[0].lines,
        vec![
            DiffLine::Context("second".to_string()),
            DiffLine::Context(String::new()),
        ]
    );
    assert_eq!((files[0].max_old_line, files[0].max_new_line), (1, 1));
    assert_eq!((files[1].max_old_line, files[1].max_new_line), (3, 3));
    assert!(files.iter().all(|file| !file.truncated));
}

#[test]
fn patch_line_maxima_use_actual_counts_and_skip_no_newline_markers() {
    let file = DiffFile::from_patch(
        "example.txt",
        concat!(
            "@@ -10,2 +20,2 @@\n",
            " keep\n",
            "-before\n",
            "\\ No newline at end of file\n",
            "+after\n",
            "\\ No newline at end of file\n",
            "@@ -100,3 +200,4 @@\n",
            "-tail before\n",
            "+tail after\n",
            "+extra\n",
        ),
        "modified",
    );

    assert_eq!((file.added, file.removed), (3, 2));
    assert_eq!((file.max_old_line, file.max_new_line), (100, 201));
    assert!(file.truncated);
}

#[test]
fn patch_line_maxima_preserve_zero_count_side_start() {
    let added = DiffFile::from_patch(
        "example.txt",
        "@@ -9,0 +10,2 @@\n+first\n+second",
        "modified",
    );
    let removed = DiffFile::from_patch(
        "example.txt",
        "@@ -10,2 +9,0 @@\n-first\n-second",
        "modified",
    );

    assert_eq!((added.max_old_line, added.max_new_line), (9, 11));
    assert_eq!((removed.max_old_line, removed.max_new_line), (11, 9));
    assert!(!added.truncated);
    assert!(!removed.truncated);
}

#[test]
fn patch_truncation_detects_either_expected_change_count_mismatch() {
    let patch = "@@ -1 +1 @@\n-before\n+after";
    for (expected_additions, expected_deletions, truncated) in [
        (None, None, false),
        (Some(1), Some(1), false),
        (Some(0), Some(1), true),
        (Some(2), Some(1), true),
        (Some(1), Some(0), true),
        (Some(1), Some(2), true),
    ] {
        let file = DiffFile::from_patch_with_expected(
            "example.txt",
            patch,
            "modified",
            expected_additions,
            expected_deletions,
        );
        assert_eq!(
            file.truncated, truncated,
            "expected additions {expected_additions:?}, deletions {expected_deletions:?}"
        );
    }
}

#[test]
fn hunk_header_starts_and_counts_are_parsed_independently() {
    assert_eq!(parse_hunk_header("@@ -10 +20 @@ function"), Some((10, 20)));
    assert_eq!(parse_hunk_counts("@@ -10 +20 @@ function"), Some((1, 1)));
    assert_eq!(parse_hunk_header("@@ -0,0 +1,2 @@"), Some((0, 1)));
    assert_eq!(parse_hunk_counts("@@ -0,0 +1,2 @@"), Some((0, 2)));

    assert_eq!(parse_hunk_header("@@ -bad,2 +bad,3 @@"), None);
    assert_eq!(parse_hunk_counts("@@ -bad,2 +bad,3 @@"), Some((2, 3)));
    assert_eq!(parse_hunk_header("@@ -1,bad +2,bad @@"), Some((1, 2)));
    assert_eq!(parse_hunk_counts("@@ -1,bad +2,bad @@"), None);
    assert_eq!(parse_hunk_header("@@ not a hunk"), None);
    assert_eq!(parse_hunk_counts("@@ not a hunk"), None);
}
