//! Pull requests that agents hand to the user to review, approve, or merge.
//!
//! Agents add entries with `rui request add`; every running rui reads the same
//! file and lists the requested PRs above the rest. Entries are removed when the
//! user clears them or when the PR is merged or closed.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};

const REQUESTS_SCHEMA: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrRequest {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    /// What the requester wants: `merge`, `approve`, or `review`.
    pub kind: String,
    /// Who asked, such as an agent's role or session name.
    #[serde(default)]
    pub from: String,
    /// Why, what to look at, and what happens after.
    #[serde(default)]
    pub note: String,
    /// RFC 3339 time the request was last added or updated.
    pub requested_at: String,
}

impl PrRequest {
    pub fn key(&self) -> (String, String, u64) {
        (self.owner.clone(), self.repo.clone(), self.number)
    }

    pub fn url(&self) -> String {
        format!(
            "https://github.com/{}/{}/pull/{}",
            self.owner, self.repo, self.number
        )
    }

    pub fn matches(&self, owner: &str, repo: &str, number: u64) -> bool {
        self.owner == owner && self.repo == repo && self.number == number
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RequestsEnvelope {
    schema: u32,
    requests: Vec<PrRequest>,
}

pub const REQUEST_KINDS: &[&str] = &["merge", "approve", "review"];

pub fn requests_path() -> Option<PathBuf> {
    Some(crate::paths::state_dir()?.join("requests.json"))
}

/// Requests on disk, oldest first. A missing or unreadable file reads as empty.
pub fn load_requests() -> Vec<PrRequest> {
    requests_path()
        .map(|path| read_requests(&path))
        .unwrap_or_default()
}

pub fn read_requests(path: &Path) -> Vec<PrRequest> {
    std::fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice::<RequestsEnvelope>(&data).ok())
        .map(|envelope| envelope.requests)
        .unwrap_or_default()
}

/// Applies `change` to the requests file under an exclusive lock, so agents and
/// rui processes writing at the same time do not drop each other's entries.
pub fn update_requests<T>(path: &Path, change: impl FnOnce(&mut Vec<PrRequest>) -> T) -> Result<T> {
    let parent = path.parent().context("requests path has no parent")?;
    std::fs::create_dir_all(parent)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(parent.join("requests.lock"))?;
    lock.lock_exclusive()?;
    let mut requests = read_requests(path);
    let result = change(&mut requests);
    let data = serde_json::to_vec_pretty(&RequestsEnvelope {
        schema: REQUESTS_SCHEMA,
        requests,
    })?;
    let temp_path = parent.join(format!("requests.json.{}.tmp", std::process::id()));
    let mut file = std::fs::File::create(&temp_path)?;
    file.write_all(&data)?;
    file.sync_all()?;
    std::fs::rename(&temp_path, path)?;
    FileExt::unlock(&lock)?;
    Ok(result)
}

/// Adds `request`, replacing an earlier request for the same PR.
pub fn upsert_request(requests: &mut Vec<PrRequest>, request: PrRequest) {
    requests.retain(|existing| existing.key() != request.key());
    requests.push(request);
}

/// Removes the request for `owner/repo#number`; returns whether one existed.
pub fn remove_request(requests: &mut Vec<PrRequest>, owner: &str, repo: &str, number: u64) -> bool {
    let before = requests.len();
    requests.retain(|request| !request.matches(owner, repo, number));
    requests.len() != before
}

/// Parses `https://github.com/OWNER/REPO/pull/N` or `OWNER/REPO#N`.
pub fn parse_pr_reference(input: &str) -> Option<(String, String, u64)> {
    let input = input.trim();
    if let Some(rest) = input
        .strip_prefix("https://github.com/")
        .or_else(|| input.strip_prefix("http://github.com/"))
    {
        let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
        if parts.len() >= 4 && parts[2] == "pull" && !parts[0].is_empty() && !parts[1].is_empty() {
            let number = parts[3].parse::<u64>().ok().filter(|&n| n > 0)?;
            return Some((parts[0].to_string(), parts[1].to_string(), number));
        }
        return None;
    }
    let (repo_part, number) = input.split_once('#')?;
    let (owner, repo) = repo_part.split_once('/')?;
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    let number = number.parse::<u64>().ok().filter(|&n| n > 0)?;
    Some((owner.to_string(), repo.to_string(), number))
}

pub fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(repo: &str, number: u64, note: &str) -> PrRequest {
        PrRequest {
            owner: "acme".into(),
            repo: repo.into(),
            number,
            kind: "merge".into(),
            from: "commander".into(),
            note: note.into(),
            requested_at: "2026-12-13T00:00:00Z".into(),
        }
    }

    #[test]
    fn parse_pr_reference_accepts_urls_and_owner_repo_hash_numbers() {
        assert_eq!(
            parse_pr_reference("https://github.com/acme/api/pull/12/files"),
            Some(("acme".into(), "api".into(), 12))
        );
        assert_eq!(
            parse_pr_reference("acme/api#12"),
            Some(("acme".into(), "api".into(), 12))
        );
        assert_eq!(parse_pr_reference("api#12"), None);
        assert_eq!(parse_pr_reference("12"), None);
        assert_eq!(
            parse_pr_reference("https://github.com/acme/api/issues/12"),
            None
        );
    }

    #[test]
    fn upsert_request_replaces_the_earlier_request_for_the_same_pr() {
        let mut requests = vec![request("api", 1, "old"), request("web", 1, "web")];
        upsert_request(&mut requests, request("api", 1, "new"));
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].note, "new");
        assert_eq!(requests[0].repo, "web");
    }

    #[test]
    fn remove_request_only_drops_the_matching_repository() {
        let mut requests = vec![request("api", 1, ""), request("web", 1, "")];
        assert!(remove_request(&mut requests, "acme", "api", 1));
        assert!(!remove_request(&mut requests, "acme", "api", 1));
        assert_eq!(requests, vec![request("web", 1, "")]);
    }

    #[test]
    fn update_requests_round_trips_through_the_file() {
        let dir = std::env::temp_dir().join(format!("rui-requests-{}", std::process::id()));
        let path = dir.join("requests.json");
        update_requests(&path, |requests| {
            upsert_request(requests, request("api", 3, "look at the migration"))
        })
        .unwrap();
        update_requests(&path, |requests| {
            upsert_request(requests, request("web", 4, ""))
        })
        .unwrap();
        let stored = read_requests(&path);
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].note, "look at the migration");
        let _ = std::fs::remove_dir_all(dir);
    }
}
