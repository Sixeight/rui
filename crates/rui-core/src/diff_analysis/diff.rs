use super::parse::{parse_hunk_counts, parse_hunk_header, replace_tabs};
use crate::terminal_text::strip_control_chars;
use std::ops::RangeInclusive;

#[derive(Debug, Clone)]
pub struct DiffFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub hunks: Vec<DiffHunk>,
    pub viewed: bool,
    pub generated: bool,
    pub documentation: bool,
    pub is_test: bool,
    pub status: String,
    pub added: usize,
    pub removed: usize,
    pub truncated: bool,
    pub lock_file_summary: Option<super::lockfile::LockFileSummary>,
    pub max_old_line: u64,
    pub max_new_line: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitAttributesPatterns {
    pub generated: Vec<(String, bool)>,
    pub documentation: Vec<(String, bool)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct MarkdownChangeLines {
    pub added: Vec<RangeInclusive<u64>>,
    pub removed_at: Vec<u64>,
}

impl DiffFile {
    pub fn is_one_sided(&self) -> bool {
        match self.status.as_str() {
            "added" | "removed" => true,
            "modified" => self.added == 0 || self.removed == 0,
            "renamed" => self.added == 0 && self.removed == 0,
            _ => false,
        }
    }

    pub fn from_patch(path: &str, patch: &str, status: &str) -> Self {
        Self::from_patch_with_expected(path, patch, status, None, None)
    }

    pub fn from_patch_with_expected(
        path: &str,
        patch: &str,
        status: &str,
        expected_additions: Option<usize>,
        expected_deletions: Option<usize>,
    ) -> Self {
        Self::from_patch_lines(
            path,
            patch.lines(),
            status,
            expected_additions,
            expected_deletions,
        )
    }

    pub(super) fn from_patch_lines<'a>(
        path: &str,
        lines: impl Iterator<Item = &'a str>,
        status: &str,
        expected_additions: Option<usize>,
        expected_deletions: Option<usize>,
    ) -> Self {
        let mut lines = lines.peekable();
        let mut hunks = Vec::new();
        let mut added = 0usize;
        let mut removed = 0usize;
        let mut max_old_line = 0;
        let mut max_new_line = 0;
        let mut truncated_by_hunk = false;
        let display_text = |s: &str| strip_control_chars(&replace_tabs(s));

        while let Some(header) = lines.next() {
            if !header.starts_with("@@") {
                continue;
            }
            let mut hunk = DiffHunk {
                header: display_text(header),
                lines: Vec::new(),
            };
            let mut actual_old = 0usize;
            let mut actual_new = 0usize;
            while let Some(line) = lines.next_if(|line| !line.starts_with("@@")) {
                let diff_line = if let Some(content) = line.strip_prefix('+') {
                    added += 1;
                    actual_new += 1;
                    DiffLine::Added(display_text(content))
                } else if let Some(content) = line.strip_prefix('-') {
                    removed += 1;
                    actual_old += 1;
                    DiffLine::Removed(display_text(content))
                } else if line.starts_with('\\') {
                    // "\ No newline at end of file" consumes no line number.
                    DiffLine::Header(display_text(line))
                } else {
                    actual_old += 1;
                    actual_new += 1;
                    DiffLine::Context(display_text(line.strip_prefix(' ').unwrap_or(line)))
                };
                hunk.lines.push(diff_line);
            }
            truncated_by_hunk = parse_hunk_counts(header)
                .is_some_and(|(old, new)| actual_old < old || actual_new < new);
            if let Some((old_start, new_start)) = parse_hunk_header(header) {
                max_old_line = max_old_line.max(old_start + actual_old.saturating_sub(1) as u64);
                max_new_line = max_new_line.max(new_start + actual_new.saturating_sub(1) as u64);
            }
            hunks.push(hunk);
        }

        let truncated_by_count = expected_additions.is_some_and(|ea| ea != added)
            || expected_deletions.is_some_and(|ed| ed != removed);

        let clean_path = strip_control_chars(path);
        let is_test = super::is_test_file(&clean_path);
        let mut file = Self {
            path: clean_path,
            previous_path: None,
            hunks,
            viewed: false,
            generated: false,
            documentation: false,
            is_test,
            status: status.to_string(),
            added,
            removed,
            truncated: truncated_by_hunk || truncated_by_count,
            lock_file_summary: None,
            max_old_line,
            max_new_line,
        };

        if super::lockfile::is_lock_file(path) {
            file.lock_file_summary = super::lockfile::summarize_lock_file(path, &file.hunks);
        }

        file
    }

    pub fn change_count(&self) -> usize {
        self.added + self.removed
    }

    pub fn added_count(&self) -> usize {
        self.added
    }

    pub fn removed_count(&self) -> usize {
        self.removed
    }

    pub fn markdown_change_lines(&self) -> MarkdownChangeLines {
        let mut added = Vec::new();
        let mut removed_at = Vec::new();
        let mut open_added: Option<RangeInclusive<u64>> = None;

        for item in super::walk_diff(&self.hunks) {
            match item.kind {
                super::DiffWalkKind::Line(DiffLine::Added(_)) => match open_added.as_mut() {
                    Some(range) if *range.end() + 1 == item.new_line => {
                        let start = *range.start();
                        *range = start..=item.new_line;
                    }
                    Some(range) => {
                        added.push(range.clone());
                        *range = item.new_line..=item.new_line;
                    }
                    None => open_added = Some(item.new_line..=item.new_line),
                },
                super::DiffWalkKind::Line(DiffLine::Removed(_)) => {
                    removed_at.push(item.new_line.max(1));
                }
                _ => {
                    if let Some(range) = open_added.take() {
                        added.push(range);
                    }
                }
            }
        }
        if let Some(range) = open_added {
            added.push(range);
        }
        removed_at.sort_unstable();
        removed_at.dedup();

        MarkdownChangeLines { added, removed_at }
    }

    pub fn markdown_diff_preview_change_lines(&self) -> MarkdownChangeLines {
        let mut added = Vec::new();
        let mut removed_at = Vec::new();
        let mut preview_line = 1u64;
        let mut open_added: Option<RangeInclusive<u64>> = None;

        for hunk in &self.hunks {
            for line in &hunk.lines {
                match line {
                    DiffLine::Added(_) => {
                        match open_added.as_mut() {
                            Some(range) if *range.end() + 1 == preview_line => {
                                let start = *range.start();
                                *range = start..=preview_line;
                            }
                            Some(range) => {
                                added.push(range.clone());
                                *range = preview_line..=preview_line;
                            }
                            None => open_added = Some(preview_line..=preview_line),
                        }
                        preview_line += 1;
                    }
                    DiffLine::Context(_) => {
                        if let Some(range) = open_added.take() {
                            added.push(range);
                        }
                        preview_line += 1;
                    }
                    DiffLine::Removed(_) => removed_at.push(preview_line),
                    DiffLine::Header(_) => {}
                }
            }
        }
        if let Some(range) = open_added {
            added.push(range);
        }
        removed_at.sort_unstable();
        removed_at.dedup();

        MarkdownChangeLines { added, removed_at }
    }

    /// Maximum line number across both old and new sides.
    pub fn max_line(&self) -> u64 {
        self.max_old_line.max(self.max_new_line)
    }

    pub fn from_status(path: &str, status: &str) -> Self {
        let msg = match status {
            "renamed" => "File renamed",
            "removed" => "File deleted",
            "added" => "File added (binary or too large)",
            _ => "Binary file or diff too large",
        };
        let clean_path = strip_control_chars(path);
        let is_test = super::is_test_file(&clean_path);
        Self {
            path: clean_path,
            previous_path: None,
            hunks: vec![DiffHunk {
                header: String::new(),
                lines: vec![DiffLine::Header(msg.to_string())],
            }],
            viewed: false,
            generated: false,
            documentation: false,
            is_test,
            status: status.to_string(),
            added: 0,
            removed: 0,
            truncated: false,
            lock_file_summary: None,
            max_old_line: 0,
            max_new_line: 0,
        }
    }

    /// Rebuild the new-side text from hunk lines (context + added).
    /// Gaps between hunks are omitted — useful as a markdown preview fallback.
    pub fn new_side_text(&self) -> String {
        let mut lines = Vec::new();
        for hunk in &self.hunks {
            for line in &hunk.lines {
                match line {
                    DiffLine::Added(s) | DiffLine::Context(s) => lines.push(s.as_str()),
                    DiffLine::Removed(_) | DiffLine::Header(_) => {}
                }
            }
        }
        lines.join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLine {
    Context(String),
    Added(String),
    Removed(String),
    Header(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileCategory {
    Source,
    Test,
    Config,
    Docs,
    Generated,
}

impl FileCategory {
    pub fn from_file(file: &DiffFile) -> Self {
        if file.generated {
            return Self::Generated;
        }
        if file.documentation {
            return Self::Docs;
        }
        if file.is_test {
            return Self::Test;
        }
        Self::from_non_test_path(&file.path)
    }

    pub fn from_path(path: &str) -> Self {
        if super::is_test_file(path) {
            return Self::Test;
        }
        Self::from_non_test_path(path)
    }

    fn from_non_test_path(path: &str) -> Self {
        let lower = path.to_lowercase();
        let basename = lower.rsplit('/').next().unwrap_or(&lower);
        if matches!(
            basename,
            "readme.md" | "changelog.md" | "license" | "license.md" | "contributing.md"
        ) || lower.ends_with(".md")
            || lower.ends_with(".txt")
            || lower.ends_with(".rst")
            || lower.starts_with("docs/")
            || lower.starts_with("doc/")
        {
            return Self::Docs;
        }
        if matches!(
            basename,
            "cargo.toml"
                | "cargo.lock"
                | "package.json"
                | "package-lock.json"
                | "yarn.lock"
                | "pnpm-lock.yaml"
                | "tsconfig.json"
                | "go.mod"
                | "go.sum"
                | "gemfile"
                | "gemfile.lock"
                | "makefile"
                | "dockerfile"
                | ".gitignore"
                | ".eslintrc.json"
                | "pyproject.toml"
                | "requirements.txt"
        ) || lower.ends_with(".toml")
            || lower.ends_with(".yaml")
            || lower.ends_with(".yml")
            || lower.ends_with(".json")
            || lower.ends_with(".lock")
        {
            return Self::Config;
        }
        Self::Source
    }

    pub fn sort_order(self) -> u8 {
        match self {
            Self::Source => 0,
            Self::Test => 1,
            Self::Config => 2,
            Self::Docs => 3,
            Self::Generated => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewFileCategory {
    Implementation,
    Tests,
    GitHub,
    Other,
}

impl ReviewFileCategory {
    pub fn from_file(file: &DiffFile) -> Self {
        let category = FileCategory::from_file(file);
        if category == FileCategory::Test {
            return Self::Tests;
        }
        if file.path.starts_with(".github/") {
            return Self::GitHub;
        }
        match category {
            FileCategory::Source => Self::Implementation,
            FileCategory::Test => Self::Tests,
            FileCategory::Config | FileCategory::Docs | FileCategory::Generated => Self::Other,
        }
    }

    pub fn all() -> [Self; 4] {
        [Self::Implementation, Self::Tests, Self::GitHub, Self::Other]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Implementation => "Implementation",
            Self::Tests => "Tests",
            Self::GitHub => "GitHub",
            Self::Other => "Other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DiffFile, ReviewFileCategory};

    #[test]
    fn markdown_change_lines_tracks_additions_and_deletion_anchors() {
        let file = DiffFile::from_patch(
            "README.md",
            "@@ -2,3 +2,4 @@\n context\n-removed\n+replacement\n+added\n tail\n@@ -10,2 +11,1 @@\n keep\n-deleted",
            "modified",
        );

        let changes = file.markdown_change_lines();

        assert_eq!(changes.added, vec![3..=4]);
        assert_eq!(changes.removed_at, vec![3, 12]);
    }

    #[test]
    fn markdown_change_lines_keeps_end_of_file_deletion_anchor() {
        let file = DiffFile::from_patch(
            "README.md",
            "@@ -1,2 +1,1 @@\n keep\n-deleted at eof",
            "modified",
        );

        assert_eq!(file.markdown_change_lines().removed_at, vec![2]);
    }

    #[test]
    fn markdown_diff_preview_change_lines_uses_compacted_hunk_positions() {
        let file = DiffFile::from_patch(
            "README.md",
            "@@ -10,2 +10,2 @@\n context\n-old\n+first change\n@@ -50,1 +50,2 @@\n context\n+second change",
            "modified",
        );

        let changes = file.markdown_diff_preview_change_lines();

        assert_eq!(changes.added, vec![2..=2, 4..=4]);
        assert_eq!(changes.removed_at, vec![2]);
    }

    #[test]
    fn review_file_category_separates_implementation_tests_github_and_other_files() {
        let implementation = DiffFile::from_status("src/main.rs", "modified");
        let test = DiffFile::from_status("tests/main_test.rs", "modified");
        let github = DiffFile::from_status(".github/workflows/ci.yml", "modified");
        let github_docs = DiffFile::from_status(".github/CONTRIBUTING.md", "modified");
        let github_test =
            DiffFile::from_status(".github/scripts/check-reviews.test.cjs", "modified");
        let mut generated = DiffFile::from_status("src/generated.rs", "modified");
        generated.generated = true;
        let docs = DiffFile::from_status("README.md", "modified");

        assert_eq!(
            ReviewFileCategory::from_file(&implementation),
            ReviewFileCategory::Implementation
        );
        assert_eq!(
            ReviewFileCategory::from_file(&test),
            ReviewFileCategory::Tests
        );
        assert_eq!(ReviewFileCategory::from_file(&github).label(), "GitHub");
        assert_eq!(
            ReviewFileCategory::from_file(&github_docs),
            ReviewFileCategory::GitHub
        );
        assert_eq!(
            ReviewFileCategory::from_file(&github_test),
            ReviewFileCategory::Tests
        );
        assert_eq!(
            ReviewFileCategory::from_file(&generated),
            ReviewFileCategory::Other
        );
        assert_eq!(
            ReviewFileCategory::from_file(&docs),
            ReviewFileCategory::Other
        );
    }

    #[test]
    fn review_file_category_treats_linguist_documentation_as_other() {
        let mut documentation = DiffFile::from_status("api/reference.go", "modified");
        documentation.documentation = true;

        assert_eq!(
            ReviewFileCategory::from_file(&documentation),
            ReviewFileCategory::Other
        );
    }

    #[test]
    fn review_file_category_respects_custom_is_test_flag() {
        let mut custom_test = DiffFile::from_status("qa/smoke.rs", "modified");
        custom_test.is_test = true;
        let mut custom_github_test =
            DiffFile::from_status(".github/scripts/verify.cjs", "modified");
        custom_github_test.is_test = true;
        let mut negated_test = DiffFile::from_status("tests/helper.rs", "modified");
        negated_test.is_test = false;
        let mut negated_github_test =
            DiffFile::from_status(".github/scripts/check_test.cjs", "modified");
        negated_github_test.is_test = false;
        let mut generated_test = DiffFile::from_status("qa/generated.rs", "modified");
        generated_test.is_test = true;
        generated_test.generated = true;

        assert_eq!(
            ReviewFileCategory::from_file(&custom_test),
            ReviewFileCategory::Tests
        );
        assert_eq!(
            ReviewFileCategory::from_file(&custom_github_test),
            ReviewFileCategory::Tests
        );
        assert_eq!(
            ReviewFileCategory::from_file(&negated_test),
            ReviewFileCategory::Implementation
        );
        assert_eq!(
            ReviewFileCategory::from_file(&negated_github_test),
            ReviewFileCategory::GitHub
        );
        assert_eq!(
            ReviewFileCategory::from_file(&generated_test),
            ReviewFileCategory::Other
        );
    }

    #[test]
    fn no_newline_marker_does_not_shift_line_numbers() {
        use super::super::{DiffLine, DiffWalkKind, walk_diff};

        // GitHub returns the "\ No newline at end of file" marker inline. It
        // belongs to the preceding line and consumes no line number of its own.
        let file = DiffFile::from_patch(
            "style.css",
            "@@ -1,3 +1,4 @@\n a\n b\n-c\n\\ No newline at end of file\n+c\n+d",
            "modified",
        );

        let added: Vec<(u64, &str)> = walk_diff(&file.hunks)
            .filter_map(|item| match item.kind {
                DiffWalkKind::Line(DiffLine::Added(content)) => {
                    Some((item.new_line, content.as_str()))
                }
                _ => None,
            })
            .collect();

        assert_eq!(added, vec![(3, "c"), (4, "d")]);
    }

    #[test]
    fn no_newline_marker_is_not_counted_as_a_change() {
        let file = DiffFile::from_patch(
            "style.css",
            "@@ -1,1 +1,1 @@\n-c\n\\ No newline at end of file\n+c",
            "modified",
        );

        assert_eq!(file.added, 1);
        assert_eq!(file.removed, 1);
        assert!(!file.truncated);
    }

    #[test]
    fn is_one_sided_for_modified_file_with_only_additions() {
        let file = DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,1 +1,2 @@\n fn main() {}\n+println!(\"hi\");",
            "modified",
        );

        assert!(file.is_one_sided());
    }

    #[test]
    fn is_one_sided_for_modified_file_with_only_removals() {
        let file = DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,2 +1,1 @@\n fn main() {}\n-println!(\"bye\");",
            "modified",
        );

        assert!(file.is_one_sided());
    }

    #[test]
    fn is_not_one_sided_for_modified_file_with_additions_and_removals() {
        let file = DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,2 +1,2 @@\n-println!(\"old\");\n+println!(\"new\");",
            "modified",
        );

        assert!(!file.is_one_sided());
    }

    #[test]
    fn new_side_text_keeps_context_and_added_lines() {
        let file = DiffFile::from_patch(
            "README.md",
            "@@ -1,2 +1,3 @@\n # Title\n-old\n+new\n+extra",
            "modified",
        );

        assert_eq!(file.new_side_text(), "# Title\nnew\nextra");
    }

    #[test]
    fn from_patch_replaces_tabs_in_hunk_header() {
        let file = DiffFile::from_patch(
            "src/driver.go",
            "@@ -10,1 +10,1 @@ \tfunc\tgetDriver() {\n-old\n+new",
            "modified",
        );

        assert!(!file.hunks[0].header.contains('\t'));
        assert_eq!(
            file.hunks[0].header,
            "@@ -10,1 +10,1 @@     func    getDriver() {"
        );
    }
}
