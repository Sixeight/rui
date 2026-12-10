use anyhow::{Context, Result};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeSummary {
    pub files: usize,
    pub additions: u64,
    pub deletions: u64,
    pub unpushed: Option<u64>,
}

fn git_output(path: &std::path::Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = std::process::Command::new("git")
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=true"])
        .args(args)
        .current_dir(path)
        .output()
        .context("Could not read worktree")?;
    if !output.status.success() {
        anyhow::bail!("Git: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(output.stdout)
}

pub fn worktree_summary(path: &std::path::Path) -> Result<WorktreeSummary> {
    let status = git_output(
        path,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let mut records = status
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    let mut files = 0;
    while let Some(record) = records.next() {
        files += 1;
        if record
            .get(..2)
            .is_some_and(|xy| xy.contains(&b'R') || xy.contains(&b'C'))
        {
            records.next();
        }
    }
    let diff = String::from_utf8(git_output(
        path,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "HEAD",
            "--",
        ],
    )?)?;
    let mut additions = 0;
    let mut deletions = 0;
    for line in diff.lines() {
        let mut fields = line.split('\t');
        additions += fields
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0);
        deletions += fields
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0);
    }
    let unpushed = git_output(path, &["rev-list", "--count", "@{upstream}..HEAD"])
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|count| count.trim().parse().ok());
    Ok(WorktreeSummary {
        files,
        additions,
        deletions,
        unpushed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(path: &std::path::Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn worktree_summary_counts_staged_unstaged_and_untracked_files_without_changing_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git(path, &["init", "-b", "feature"]);
        std::fs::write(path.join("tracked.txt"), "a\nb\n").unwrap();
        std::fs::write(path.join("rename.txt"), "keep\n").unwrap();
        git(path, &["add", "."]);
        git(
            path,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "base",
            ],
        );
        std::fs::write(path.join("tracked.txt"), "a\nb\nc\n").unwrap();
        git(path, &["add", "tracked.txt"]);
        std::fs::write(path.join("tracked.txt"), "a\nc\nd\n").unwrap();
        git(path, &["mv", "rename.txt", "renamed.txt"]);
        std::fs::write(path.join("untracked.txt"), "untouched\n").unwrap();
        let summary = worktree_summary(path).unwrap();
        assert_eq!(summary.files, 3);
        assert_eq!((summary.additions, summary.deletions), (2, 1));
        assert_eq!(summary.unpushed, None);
        assert_eq!(
            std::fs::read_to_string(path.join("untracked.txt")).unwrap(),
            "untouched\n"
        );
        git(path, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
        git(path, &["config", "branch.feature.remote", "origin"]);
        git(
            path,
            &["config", "branch.feature.merge", "refs/heads/feature"],
        );
        git(
            path,
            &[
                "config",
                "remote.origin.url",
                "https://example.invalid/repo.git",
            ],
        );
        git(
            path,
            &[
                "config",
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/origin/*",
            ],
        );
        git(
            path,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "staged",
            ],
        );
        assert_eq!(worktree_summary(path).unwrap().unpushed, Some(1));
    }
}
