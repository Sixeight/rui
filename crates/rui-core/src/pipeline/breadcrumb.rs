use crate::source::SourceAnalyzer;
use crate::types::{DiffHunk, DiffLine, parse_hunk_header};

/// Pick the 1-based new-side line that best represents a hunk's scope.
///
/// Git hunks start with ~3 context lines before the change, which frequently
/// sit in the previous function or top-level whitespace. Using the first Added
/// line anchors the breadcrumb on the actual change while falling back to the
/// hunk's `new_start` when there are no added lines.
fn hunk_scope_row(hunk: &DiffHunk) -> usize {
    let Some((_, new_start)) = parse_hunk_header(&hunk.header) else {
        return 0;
    };
    if new_start == 0 {
        return 0;
    }
    let mut new_line = new_start as usize;
    for line in &hunk.lines {
        match line {
            DiffLine::Added(_) => return new_line,
            DiffLine::Context(_) => new_line += 1,
            DiffLine::Removed(_) | DiffLine::Header(_) => {}
        }
    }
    new_start as usize
}

pub fn compute_file_breadcrumbs(
    hunks: &[DiffHunk],
    file_path: &str,
    source: &str,
    analyzer: &dyn SourceAnalyzer,
) -> Vec<Option<String>> {
    let rows: Vec<_> = hunks.iter().map(hunk_scope_row).collect();
    let scopes = analyzer.scopes(file_path, source, &rows);
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            if *row == 0 {
                return None;
            }
            scopes
                .get(i)
                .and_then(Option::as_ref)
                .map(crate::source::ScopePath::display)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{FileImports, ScopePath, ScopeSegment};
    struct ShortScopes;
    impl SourceAnalyzer for ShortScopes {
        fn scopes(&self, _: &str, _: &str, _: &[usize]) -> Vec<Option<ScopePath>> {
            vec![Some(ScopePath {
                segments: vec![ScopeSegment {
                    kind: "scope".into(),
                    name: "name".into(),
                }],
            })]
        }
        fn imports(&self, _: &str, _: &str) -> Vec<String> {
            vec![]
        }
        fn resolve_imports(&self, _: &[&str], _: &[FileImports]) -> Vec<(usize, usize)> {
            vec![]
        }
    }
    #[test]
    fn short_scope_results_preserve_hunk_positions_and_row_zero() {
        let hunks: Vec<_> = ["@@ -1 +1 @@", "invalid", "@@ -2 +2 @@"]
            .iter()
            .map(|header| DiffHunk {
                header: (*header).into(),
                lines: vec![],
            })
            .collect();
        assert_eq!(
            compute_file_breadcrumbs(&hunks, "x.any", "", &ShortScopes),
            vec![Some("scope name".into()), None, None]
        );
        let hunks = [DiffHunk {
            header: "@@ -0,0 +0,0 @@".into(),
            lines: vec![],
        }];
        assert_eq!(
            compute_file_breadcrumbs(&hunks, "x.any", "", &ShortScopes),
            vec![None]
        );
    }

    #[test]
    fn hunk_scope_row_targets_first_added_line_past_leading_context() {
        let hunk = DiffHunk {
            header: "@@ -10,5 +10,6 @@".into(),
            lines: vec![
                DiffLine::Context("}".into()),
                DiffLine::Context("".into()),
                DiffLine::Context("fn target() {".into()),
                DiffLine::Added("    work();".into()),
            ],
        };
        assert_eq!(hunk_scope_row(&hunk), 13);
    }
}
