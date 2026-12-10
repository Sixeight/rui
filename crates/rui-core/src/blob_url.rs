// Copyright (c) 2026 Tomohiro
// SPDX-License-Identifier: MIT

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobUrlInfo {
    pub owner: String,
    pub repo: String,
    pub git_ref: String,
    pub path: String,
    pub start_line: u64,
    pub end_line: Option<u64>,
}

pub fn parse_blob_url(url: &str) -> Option<BlobUrlInfo> {
    let url = url.strip_prefix("https://github.com/")?;
    let (path_part, fragment) = url.split_once('#')?;
    let mut parts = path_part.splitn(4, '/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let blob = parts.next()?;
    if blob != "blob" {
        return None;
    }
    let rest = parts.next()?;
    let (git_ref, file_path) = rest.split_once('/')?;
    // These parts go into an authenticated API path, so none may leave it.
    let all_plain = [owner, repo, git_ref]
        .into_iter()
        .chain(file_path.split('/'))
        .all(is_plain_segment);
    if !all_plain {
        return None;
    }

    let range = fragment.strip_prefix('L')?;
    let (start_line, end_line) = if let Some((start, end)) = range.split_once("-L") {
        (start.parse().ok()?, Some(end.parse().ok()?))
    } else {
        (range.parse().ok()?, None)
    };

    Some(BlobUrlInfo {
        owner: owner.to_string(),
        repo: repo.to_string(),
        git_ref: git_ref.to_string(),
        path: file_path.to_string(),
        start_line,
        end_line,
    })
}

/// A path segment that is not a dot segment (also when percent-encoded) and
/// cannot start a query or smuggle in another separator.
fn is_plain_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if lower.contains(['?', '\\']) || lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    let decoded_dots = lower.replace("%2e", ".");
    !matches!(decoded_dots.as_str(), "" | "." | "..")
}

#[cfg(test)]
mod tests {
    use super::parse_blob_url;

    #[test]
    fn parse_blob_url_single_line() {
        let url = "https://github.com/octocat/hello-world/blob/a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2/src/app/handler.go#L584";
        let parsed = parse_blob_url(url).unwrap();
        assert_eq!(parsed.owner, "octocat");
        assert_eq!(parsed.repo, "hello-world");
        assert_eq!(parsed.git_ref, "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2");
        assert_eq!(parsed.path, "src/app/handler.go");
        assert_eq!(parsed.start_line, 584);
        assert_eq!(parsed.end_line, None);
    }

    #[test]
    fn parse_blob_url_line_range() {
        let url = "https://github.com/owner/repo/blob/main/src/lib.rs#L10-L20";
        let parsed = parse_blob_url(url).unwrap();
        assert_eq!(parsed.owner, "owner");
        assert_eq!(parsed.repo, "repo");
        assert_eq!(parsed.git_ref, "main");
        assert_eq!(parsed.path, "src/lib.rs");
        assert_eq!(parsed.start_line, 10);
        assert_eq!(parsed.end_line, Some(20));
    }

    #[test]
    fn parse_blob_url_no_fragment() {
        let url = "https://github.com/owner/repo/blob/main/src/lib.rs";
        assert!(parse_blob_url(url).is_none());
    }

    #[test]
    fn parse_blob_url_not_github() {
        let url = "https://gitlab.com/owner/repo/blob/main/src/lib.rs#L10";
        assert!(parse_blob_url(url).is_none());
    }

    #[test]
    fn parse_blob_url_rejects_segments_that_escape_the_contents_endpoint() {
        // Each would make the authenticated contents request hit another API path.
        for url in [
            "https://github.com/o/r/blob/main/../../../user#L1",
            "https://github.com/o/r/blob/main/a/%2e%2e/%2E%2E/user#L1",
            "https://github.com/o/r/blob/main/a..%2F..%2Fuser#L1",
            "https://github.com/o/r/blob/main/a.rs?ref=x#L1",
            "https://github.com/o/r/blob/../a.rs#L1",
        ] {
            assert!(parse_blob_url(url).is_none(), "{url}");
        }
    }

    #[test]
    fn parse_blob_url_keeps_percent_encoded_file_names() {
        let url = "https://github.com/o/r/blob/main/docs/my%20file.md#L3";
        assert_eq!(parse_blob_url(url).unwrap().path, "docs/my%20file.md");
    }

    #[test]
    fn parse_blob_url_nested_path() {
        let url = "https://github.com/org/repo/blob/abc123/a/b/c/d.go#L1-L100";
        let parsed = parse_blob_url(url).unwrap();
        assert_eq!(parsed.path, "a/b/c/d.go");
        assert_eq!(parsed.start_line, 1);
        assert_eq!(parsed.end_line, Some(100));
    }
}
