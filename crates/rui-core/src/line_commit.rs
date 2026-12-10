//! Resolve which PR commit introduced the current Added/Removed diff line.

use std::path::Path;

use crate::types::{DiffFile, DiffLine, DiffWalkKind, PrCommit, walk_diff};

/// Query identifying an Added/Removed line within a PR diff.
#[derive(Debug, Clone)]
pub struct LineCommitQuery {
    pub path: String,
    pub added: bool,
    pub content: String,
    pub line: u64,
}

/// Find the earliest commit (by index) whose single-commit diff for a file
/// introduces an added/removed line with the given content.
///
/// `files[i]` is the per-commit `DiffFile` for the target path (or `None` if
/// untouched). Across commits the oldest match wins; `target_line` only
/// disambiguates multiple hits inside one commit's patch.
pub fn find_pr_commit_for_line(
    files: &[Option<&DiffFile>],
    added: bool,
    content: &str,
    target_line: u64,
) -> Option<usize> {
    for (idx, file) in files.iter().enumerate() {
        let Some(file) = file else {
            continue;
        };
        if best_match_distance_in_file(file, added, content, target_line).is_some() {
            return Some(idx);
        }
    }
    None
}

/// Patch-string convenience for tests and callers that only have hunk text.
#[cfg(test)]
pub fn find_pr_commit_for_line_in_patches(
    patches: &[Option<&str>],
    added: bool,
    content: &str,
    target_line: u64,
) -> Option<usize> {
    let owned: Vec<Option<DiffFile>> = patches
        .iter()
        .map(|p| {
            p.filter(|s| !s.is_empty())
                .map(|s| DiffFile::from_patch("file", s, "modified"))
        })
        .collect();
    let refs: Vec<Option<&DiffFile>> = owned.iter().map(|f| f.as_ref()).collect();
    find_pr_commit_for_line(&refs, added, content, target_line)
}

fn best_match_distance_in_file(
    file: &DiffFile,
    added: bool,
    content: &str,
    target_line: u64,
) -> Option<u64> {
    let mut best_distance: Option<u64> = None;

    for item in walk_diff(&file.hunks) {
        let DiffWalkKind::Line(dl) = item.kind else {
            continue;
        };
        let matches = match (added, dl) {
            (true, DiffLine::Added(c)) => c == content,
            (false, DiffLine::Removed(c)) => c == content,
            _ => false,
        };
        if !matches {
            continue;
        }
        let line = if added { item.new_line } else { item.old_line };
        let distance = line.abs_diff(target_line);
        best_distance = Some(match best_distance {
            Some(d) => d.min(distance),
            None => distance,
        });
    }

    best_distance
}

/// Whether a single-commit patch introduces the given line change.
#[cfg(test)]
pub fn patch_introduces_line(patch: &str, added: bool, content: &str, target_line: u64) -> bool {
    let file = DiffFile::from_patch("file", patch, "modified");
    best_match_distance_in_file(&file, added, content, target_line).is_some()
}

/// Resolve the PR commit that introduced a line change using a local git repo.
///
/// For added lines, prefers `git blame` against `head_sha` when that SHA is in
/// `commits`. Falls back to scanning single-commit diffs oldest-first.
pub fn resolve_line_commit_local(
    root: &Path,
    base_sha: &str,
    head_sha: &str,
    commits: &[PrCommit],
    query: &LineCommitQuery,
) -> Option<PrCommit> {
    if commits.is_empty() {
        return None;
    }

    if query.added
        && let Some(sha) = crate::local::blame_line_sha(root, head_sha, &query.path, query.line)
        && let Some(commit) = commits
            .iter()
            .find(|c| c.sha == sha || sha.starts_with(&c.sha) || c.sha.starts_with(&sha))
    {
        return Some(commit.clone());
    }

    let mut files: Vec<Option<DiffFile>> = Vec::with_capacity(commits.len());
    for (idx, commit) in commits.iter().enumerate() {
        let parent = if idx == 0 {
            base_sha
        } else {
            commits[idx - 1].sha.as_str()
        };
        files.push(crate::local::file_diff_between(
            root,
            parent,
            &commit.sha,
            &query.path,
        ));
    }
    let refs: Vec<Option<&DiffFile>> = files.iter().map(|f| f.as_ref()).collect();
    let idx = find_pr_commit_for_line(&refs, query.added, &query.content, query.line)?;
    commits.get(idx).cloned()
}

/// Resolve via GitHub compare API (one request per commit until a match).
pub fn resolve_line_commit_github(
    owner: &str,
    repo: &str,
    base_sha: &str,
    commits: &[PrCommit],
    query: &LineCommitQuery,
) -> Option<PrCommit> {
    if commits.is_empty() {
        return None;
    }

    for (idx, commit) in commits.iter().enumerate() {
        let parent = if idx == 0 {
            base_sha
        } else {
            commits[idx - 1].sha.as_str()
        };
        let Ok(files) =
            crate::github::client::fetch_compare_files(owner, repo, parent, &commit.sha)
        else {
            continue;
        };
        let Some(file) = files.iter().find(|f| {
            f.path == query.path || f.previous_path.as_deref() == Some(query.path.as_str())
        }) else {
            continue;
        };
        if best_match_distance_in_file(file, query.added, &query.content, query.line).is_some() {
            return Some(commit.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_earliest_commit_that_adds_line() {
        let patches = [
            Some("@@ -1,1 +1,2 @@\n context\n+foo\n"),
            Some("@@ -2,1 +2,2 @@\n foo\n+bar\n"),
        ];
        assert_eq!(
            find_pr_commit_for_line_in_patches(&patches, true, "foo", 2),
            Some(0)
        );
        assert_eq!(
            find_pr_commit_for_line_in_patches(&patches, true, "bar", 3),
            Some(1)
        );
    }

    #[test]
    fn finds_earliest_commit_that_removes_line() {
        let patches = [
            Some("@@ -1,2 +1,1 @@\n-old\n keep\n"),
            Some("@@ -1,2 +1,1 @@\n keep\n-gone\n"),
        ];
        assert_eq!(
            find_pr_commit_for_line_in_patches(&patches, false, "old", 1),
            Some(0)
        );
        assert_eq!(
            find_pr_commit_for_line_in_patches(&patches, false, "gone", 2),
            Some(1)
        );
    }

    #[test]
    fn returns_none_for_missing_content() {
        let patches = [Some("@@ -1,1 +1,2 @@\n context\n+foo\n")];
        assert_eq!(
            find_pr_commit_for_line_in_patches(&patches, true, "nope", 2),
            None
        );
        assert_eq!(
            find_pr_commit_for_line_in_patches(&patches, false, "foo", 1),
            None
        );
    }

    #[test]
    fn skips_none_and_empty_patches() {
        let patches = [None, Some(""), Some("@@ -1,1 +1,2 @@\n context\n+target\n")];
        assert_eq!(
            find_pr_commit_for_line_in_patches(&patches, true, "target", 2),
            Some(2)
        );
    }

    #[test]
    fn prefers_oldest_when_same_content_added_twice() {
        let patches = [Some("@@ -1,0 +1,1 @@\n+}\n"), Some("@@ -5,0 +5,1 @@\n+}\n")];
        assert_eq!(
            find_pr_commit_for_line_in_patches(&patches, true, "}", 5),
            Some(0)
        );
    }

    #[test]
    fn patch_introduces_line_matches_added_and_removed() {
        let patch = "@@ -1,2 +1,2 @@\n-old\n+new\n context\n";
        assert!(patch_introduces_line(patch, true, "new", 1));
        assert!(patch_introduces_line(patch, false, "old", 1));
        assert!(!patch_introduces_line(patch, true, "old", 1));
    }
}
