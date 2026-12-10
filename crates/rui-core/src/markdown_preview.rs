use std::path::Path;

use crate::{local, types::DiffFile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkdownPreviewSource {
    File,
    Git,
    Diff,
}

impl MarkdownPreviewSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Git => "git",
            Self::Diff => "diff",
        }
    }
}

pub fn is_markdown_path(path: &str) -> bool {
    let path = path.split_once('#').map_or(path, |(base, _)| base);
    let path = path.split_once('?').map_or(path, |(base, _)| base);
    let normalized = path.to_ascii_lowercase();
    normalized.ends_with(".md") || normalized.ends_with(".markdown")
}

pub fn resolve_markdown_preview_content(
    path: &str,
    file_root: Option<&Path>,
    git_root: &Path,
    head_sha: Option<&str>,
    file: &DiffFile,
) -> Option<(String, MarkdownPreviewSource)> {
    if !is_markdown_path(path) {
        return None;
    }
    if let Some(root) = file_root
        && let Some(content) = local::read_file_content(root, path)
    {
        return Some((content, MarkdownPreviewSource::File));
    }
    if let Some(sha) = head_sha
        && !sha.is_empty()
        && let Some(content) = local::git_show_content(git_root, sha, path)
    {
        return Some((content, MarkdownPreviewSource::Git));
    }
    let from_diff = file.new_side_text();
    if from_diff.is_empty() {
        return None;
    }
    Some((from_diff, MarkdownPreviewSource::Diff))
}

#[cfg(test)]
mod tests {
    use super::{MarkdownPreviewSource, is_markdown_path, resolve_markdown_preview_content};
    use crate::types::DiffFile;
    use std::path::Path;

    #[test]
    fn markdown_paths_accept_both_extensions_and_url_suffixes() {
        assert!(is_markdown_path("README.md"));
        assert!(is_markdown_path("docs/guide.markdown?plain=1"));
        assert!(!is_markdown_path("src/main.rs"));
    }

    #[test]
    fn preview_prefers_full_file_then_diff_content() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("README.md"), "# From disk\n").unwrap();
        let file = DiffFile::from_patch(
            "README.md",
            "@@ -1 +1 @@\n-# Before\n+# From diff",
            "modified",
        );
        assert_eq!(
            resolve_markdown_preview_content(
                "README.md",
                Some(dir.path()),
                dir.path(),
                None,
                &file
            ),
            Some(("# From disk\n".into(), MarkdownPreviewSource::File))
        );
        assert_eq!(
            resolve_markdown_preview_content("README.md", None, dir.path(), None, &file),
            Some(("# From diff".into(), MarkdownPreviewSource::Diff))
        );
        assert_eq!(
            resolve_markdown_preview_content("README.rs", None, Path::new("/tmp"), None, &file),
            None
        );
    }

    #[test]
    fn preview_reads_git_object_before_using_diff() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };
        git(&["init", "-b", "main"]);
        std::fs::write(dir.path().join("README.md"), "# From Git\n").unwrap();
        git(&["add", "README.md"]);
        git(&[
            "-c",
            "commit.gpgSign=false",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "initial",
        ]);
        let head = git(&["rev-parse", "HEAD"]);
        std::fs::remove_file(dir.path().join("README.md")).unwrap();
        let file = DiffFile::from_patch("README.md", "@@ -0,0 +1 @@\n+# From diff", "added");
        assert_eq!(
            resolve_markdown_preview_content(
                "README.md",
                None,
                dir.path(),
                Some(head.trim()),
                &file
            ),
            Some(("# From Git\n".into(), MarkdownPreviewSource::Git))
        );
    }
}
