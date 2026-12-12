use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::inbox::InboxStore;
use crate::types::{PrGroups, PrListScope, PullRequest, PullRequestReadiness};

const REPO_STATUS_SCHEMA: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoStatus {
    pub schema: u32,
    pub repository: String,
    pub scope: String,
    pub pull_requests: Vec<PrStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrStatus {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    pub branch: String,
    pub draft: bool,
    pub readiness: String,
    pub unresolved_threads: Option<u64>,
    pub unseen_changes: Vec<String>,
    pub muted: bool,
    pub agent: Option<String>,
    pub section: Option<String>,
}

impl RepoStatus {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        owner: &str,
        repo: &str,
        scope: PrListScope,
        prs: &[PullRequest],
        inbox: &InboxStore,
        muted: &HashSet<u64>,
        agent_states: &HashMap<String, String>,
        groups: &PrGroups,
    ) -> Self {
        Self {
            schema: REPO_STATUS_SCHEMA,
            repository: format!("{owner}/{repo}"),
            scope: match scope {
                PrListScope::Involved => "involved",
                PrListScope::AllOpen => "all open",
                PrListScope::Mine => "mine",
            }
            .to_string(),
            pull_requests: prs
                .iter()
                .map(|pr| PrStatus {
                    number: pr.number,
                    title: pr.title.clone(),
                    url: format!(
                        "https://github.com/{}/{}/pull/{}",
                        pr.owner, pr.repo, pr.number
                    ),
                    author: pr.author.clone(),
                    branch: pr.head_ref_name.clone(),
                    draft: pr.draft,
                    readiness: PullRequestReadiness::from_pull_request(pr).overview_line(),
                    unresolved_threads: pr
                        .unresolved_threads_hydrated
                        .then_some(pr.unresolved_review_thread_count),
                    unseen_changes: inbox
                        .changes(pr)
                        .into_iter()
                        .map(|change| change.label().to_string())
                        .collect(),
                    muted: muted.contains(&crate::types::pr_store_key(repo, &pr.repo, pr.number)),
                    agent: agent_states
                        .get(&crate::background_agent::agent_identity(
                            &pr.owner, &pr.repo, pr.number,
                        ))
                        .cloned(),
                    section: groups
                        .group_of(crate::types::pr_store_key(repo, &pr.repo, pr.number))
                        .map(str::to_string),
                })
                .collect(),
        }
    }
}

pub fn status_path(owner: &str, repo: &str) -> Option<PathBuf> {
    Some(crate::github::client::pr_cache_path(owner, repo)?.join("status.json"))
}

/// Writes the snapshot only when its content changed, so the file's mtime
/// tells a reader when the PR state last moved.
#[derive(Debug)]
pub struct RepoStatusWriter {
    path: PathBuf,
    written: Option<Vec<u8>>,
}

impl RepoStatusWriter {
    pub fn new(path: PathBuf) -> Self {
        Self {
            written: std::fs::read(&path).ok(),
            path,
        }
    }

    pub fn publish(&mut self, status: &RepoStatus) -> bool {
        let Ok(data) = serde_json::to_vec_pretty(status) else {
            return false;
        };
        if self.written.as_ref() == Some(&data) || !write_atomically(&self.path, &data) {
            return false;
        }
        self.written = Some(data);
        true
    }
}

fn write_atomically(path: &Path, data: &[u8]) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }
    let temp_path = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let written = std::fs::File::create(&temp_path).is_ok_and(|mut file| {
        file.write_all(data).is_ok()
            && file.sync_all().is_ok()
            && std::fs::rename(&temp_path, path).is_ok()
    });
    if !written {
        let _ = std::fs::remove_file(temp_path);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ChecksState, PrGroups};

    fn pr(number: u64) -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", number);
        pr.title = format!("PR {number}");
        pr.author = "alice".into();
        pr.head_ref_name = format!("feature-{number}");
        pr.status_hydrated = true;
        pr.checks_state = ChecksState::Failure;
        pr.unresolved_threads_hydrated = true;
        pr.unresolved_review_thread_count = 2;
        pr
    }

    fn json(status: &RepoStatus) -> serde_json::Value {
        serde_json::to_value(status).unwrap()
    }

    #[test]
    fn snapshot_describes_each_pr_as_rui_shows_it() {
        let prs = vec![pr(1), pr(2)];
        let mut inbox = InboxStore::default();
        inbox.acknowledge(&prs[0]);
        let mut seen = prs.clone();
        seen[0].comment_count += 1;
        let agents = HashMap::from([(
            crate::background_agent::agent_identity("owner", "repo", 2),
            "blocked".to_string(),
        )]);
        let mut groups = PrGroups::default();
        groups.assign(2, Some("Devices")).unwrap();
        let status = RepoStatus::new(
            "owner",
            "repo",
            PrListScope::AllOpen,
            &seen,
            &inbox,
            &HashSet::from([2]),
            &agents,
            &groups,
        );

        let value = json(&status);
        assert_eq!(value["repository"], "owner/repo");
        assert_eq!(value["scope"], "all open");
        let first = &value["pull_requests"][0];
        assert_eq!(first["number"], 1);
        assert_eq!(first["url"], "https://github.com/owner/repo/pull/1");
        assert_eq!(first["branch"], "feature-1");
        assert_eq!(
            first["readiness"],
            crate::types::PullRequestReadiness::from_pull_request(&seen[0]).overview_line()
        );
        assert_eq!(first["unresolved_threads"], 2);
        assert_eq!(first["unseen_changes"], serde_json::json!(["comments"]));
        assert_eq!(first["muted"], false);
        assert!(first["agent"].is_null());
        assert!(first["section"].is_null());
        let second = &value["pull_requests"][1];
        assert_eq!(second["muted"], true);
        assert_eq!(second["agent"], "blocked");
        assert_eq!(second["section"], "Devices");
    }

    #[test]
    fn unhydrated_thread_count_is_unknown_rather_than_zero() {
        let mut prs = vec![pr(1)];
        prs[0].unresolved_threads_hydrated = false;
        let agents = HashMap::new();
        let status = RepoStatus::new(
            "owner",
            "repo",
            PrListScope::Involved,
            &prs,
            &InboxStore::default(),
            &HashSet::new(),
            &agents,
            &PrGroups::default(),
        );
        assert!(json(&status)["pull_requests"][0]["unresolved_threads"].is_null());
    }

    #[test]
    fn writer_rewrites_the_file_only_when_the_state_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/status.json");
        let mut writer = RepoStatusWriter::new(path.clone());
        let mut prs = vec![pr(1)];
        let inbox = InboxStore::default();
        let (muted, agents, groups) = (HashSet::new(), HashMap::new(), PrGroups::default());
        let mut publish = |prs: &[PullRequest]| {
            writer.publish(&RepoStatus::new(
                "owner",
                "repo",
                PrListScope::Mine,
                prs,
                &inbox,
                &muted,
                &agents,
                &groups,
            ))
        };

        assert!(publish(&prs));
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["pull_requests"][0]["number"], 1);

        std::fs::remove_file(&path).unwrap();
        assert!(!publish(&prs));
        assert!(!path.exists());

        prs[0].draft = true;
        assert!(publish(&prs));
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["pull_requests"][0]["draft"], true);
    }

    #[test]
    fn restarting_with_unchanged_state_keeps_the_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        let prs = vec![pr(1)];
        let (inbox, muted, agents) = (InboxStore::default(), HashSet::new(), HashMap::new());
        let status = RepoStatus::new(
            "owner",
            "repo",
            PrListScope::Mine,
            &prs,
            &inbox,
            &muted,
            &agents,
            &PrGroups::default(),
        );
        assert!(RepoStatusWriter::new(path.clone()).publish(&status));
        assert!(!RepoStatusWriter::new(path).publish(&status));
    }
}
