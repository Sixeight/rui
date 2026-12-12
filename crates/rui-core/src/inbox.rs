use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::types::{ChecksState, PullRequest, ReviewerState};

const INBOX_SCHEMA: u32 = 1;
static INBOX_WRITE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrChange {
    Commits,
    Comments,
    Review,
    Ci,
}

impl PrChange {
    pub fn label(self) -> &'static str {
        match self {
            Self::Commits => "commits",
            Self::Comments => "comments",
            Self::Review => "review",
            Self::Ci => "CI",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct StatusSnapshot {
    checks_state: ChecksState,
    review_decision: Option<String>,
    reviewers: Vec<(String, ReviewerState)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PrSnapshot {
    updated_at: String,
    head_oid: String,
    commit_count: u64,
    comment_count: u64,
    status: Option<StatusSnapshot>,
    unresolved_threads: Option<u64>,
}

impl PrSnapshot {
    fn from_pr(pr: &PullRequest) -> Self {
        let status = pr.status_hydrated.then(|| {
            let mut reviewers = pr
                .reviewers
                .iter()
                .filter(|reviewer| !reviewer.is_bot)
                .map(|reviewer| (reviewer.login.clone(), reviewer.state))
                .collect::<Vec<_>>();
            reviewers.sort_by(|left, right| left.0.cmp(&right.0));
            StatusSnapshot {
                checks_state: pr.checks_state,
                review_decision: pr.review_decision.clone(),
                reviewers,
            }
        });
        Self {
            updated_at: pr.updated_at.clone(),
            head_oid: pr.head_oid.clone(),
            commit_count: pr.commit_count,
            comment_count: pr.comment_count,
            status,
            unresolved_threads: pr
                .unresolved_threads_hydrated
                .then_some(pr.unresolved_review_thread_count),
        }
    }

    fn changes(&self, current: &Self) -> BTreeSet<PrChange> {
        let mut changes = BTreeSet::new();
        if (!self.head_oid.is_empty()
            && !current.head_oid.is_empty()
            && self.head_oid != current.head_oid)
            || current.commit_count > self.commit_count
        {
            changes.insert(PrChange::Commits);
        }
        if current.comment_count > self.comment_count
            || self
                .unresolved_threads
                .zip(current.unresolved_threads)
                .is_some_and(|(seen, now)| seen != now)
        {
            changes.insert(PrChange::Comments);
        }
        if let (Some(seen), Some(now)) = (&self.status, &current.status) {
            if seen.checks_state != now.checks_state {
                changes.insert(PrChange::Ci);
            }
            if seen.review_decision != now.review_decision || seen.reviewers != now.reviewers {
                changes.insert(PrChange::Review);
            }
        }
        changes
    }

    fn absorb_first_hydration(&mut self, current: &Self) -> bool {
        let mut changed = false;
        if self.status.is_none() && current.status.is_some() {
            self.status = current.status.clone();
            changed = true;
        }
        if self.unresolved_threads.is_none() && current.unresolved_threads.is_some() {
            self.unresolved_threads = current.unresolved_threads;
            changed = true;
        }
        changed
    }

    #[cfg(test)]
    fn test_fixture() -> Self {
        Self {
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            head_oid: "old-head".to_string(),
            commit_count: 1,
            comment_count: 1,
            status: Some(StatusSnapshot {
                checks_state: ChecksState::Success,
                review_decision: Some("APPROVED".to_string()),
                reviewers: Vec::new(),
            }),
            unresolved_threads: Some(0),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct InboxEnvelope {
    schema: u32,
    snapshots: HashMap<String, PrSnapshot>,
}

#[derive(Debug, Default)]
pub struct InboxStore {
    snapshots: HashMap<String, PrSnapshot>,
    /// Keys this process dropped. Kept so that merging with the on-disk copy
    /// on save does not resurrect them.
    pruned: HashSet<String>,
    path: Option<std::path::PathBuf>,
}

impl InboxStore {
    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        let legacy = Self::legacy_path();
        Self::load_from_with_legacy(&path, legacy.as_deref())
    }

    fn load_from_with_legacy(path: &std::path::Path, legacy: Option<&std::path::Path>) -> Self {
        let snapshots = if path.exists() {
            Self::read_snapshots(path)
        } else if let Some(legacy_path) = legacy.filter(|legacy_path| legacy_path.exists()) {
            Self::read_snapshots(legacy_path)
        } else {
            HashMap::new()
        };
        Self {
            snapshots,
            pruned: HashSet::new(),
            path: Some(path.to_path_buf()),
        }
    }

    #[cfg(test)]
    fn load_from(path: &std::path::Path) -> Self {
        Self::load_from_with_legacy(path, None)
    }

    fn read_snapshots(path: &std::path::Path) -> HashMap<String, PrSnapshot> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|data| serde_json::from_str::<InboxEnvelope>(&data).ok())
            .filter(|envelope| envelope.schema == INBOX_SCHEMA)
            .map(|envelope| envelope.snapshots)
            .unwrap_or_default()
    }

    pub fn observe(&mut self, pr: &PullRequest) -> bool {
        let key = Self::key(pr);
        let current = PrSnapshot::from_pr(pr);
        match self.snapshots.get_mut(&key) {
            Some(snapshot) => snapshot.absorb_first_hydration(&current),
            None => {
                self.snapshots.insert(key, current);
                true
            }
        }
    }

    pub fn acknowledge(&mut self, pr: &PullRequest) {
        self.snapshots
            .insert(Self::key(pr), PrSnapshot::from_pr(pr));
    }

    pub fn changes(&self, pr: &PullRequest) -> BTreeSet<PrChange> {
        let current = PrSnapshot::from_pr(pr);
        self.snapshots
            .get(&Self::key(pr))
            .map(|snapshot| snapshot.changes(&current))
            .unwrap_or_default()
    }

    /// Drop snapshots of `owner/repo` PRs missing from `active`, whose entries are
    /// `crate::types::pr_store_key` values for that scope (plain numbers for one repo).
    pub fn retain_repo(&mut self, owner: &str, repo: &str, active: &HashSet<u64>) -> bool {
        let org_wide = crate::types::is_org_wide(repo);
        let prefix = if org_wide {
            format!("{owner}/")
        } else {
            format!("{owner}/{repo}#")
        };
        let dropped: Vec<String> = self
            .snapshots
            .keys()
            .filter(|key| {
                key.strip_prefix(&prefix).is_some_and(|rest| {
                    let (pr_repo, number) = if org_wide {
                        match rest.split_once('#') {
                            Some(parts) => parts,
                            None => return false,
                        }
                    } else {
                        (repo, rest)
                    };
                    !number.parse::<u64>().is_ok_and(|number| {
                        active.contains(&crate::types::pr_store_key(repo, pr_repo, number))
                    })
                })
            })
            .cloned()
            .collect();
        for key in &dropped {
            self.snapshots.remove(key);
        }
        let changed = !dropped.is_empty();
        self.pruned.extend(dropped);
        changed
    }

    pub fn save(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        self.save_to(&path);
    }

    fn save_to(&mut self, path: &std::path::Path) {
        let Some(parent) = path.parent() else { return };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        // Merge with whatever is on disk: another rui process watching a
        // different repository holds its own snapshot of this file and would
        // otherwise be overwritten wholesale.
        let mut snapshots = Self::read_snapshots(path);
        snapshots.retain(|key, _| !self.pruned.contains(key));
        snapshots.extend(
            self.snapshots
                .iter()
                .map(|(key, snapshot)| (key.clone(), snapshot.clone())),
        );
        let envelope = InboxEnvelope {
            schema: INBOX_SCHEMA,
            snapshots,
        };
        let Ok(data) = serde_json::to_vec(&envelope) else {
            return;
        };
        let write_id = INBOX_WRITE_ID.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!("inbox.json.{}.{write_id}.tmp", std::process::id()));
        let Ok(mut file) = std::fs::File::create(&temp_path) else {
            return;
        };
        if file.write_all(&data).is_ok()
            && file.sync_all().is_ok()
            && std::fs::rename(&temp_path, path).is_ok()
        {
            // The removals are now on disk. Holding on to them would suppress
            // the same keys forever, deleting them again if another process
            // legitimately records them later.
            self.pruned.clear();
            if let Ok(dir) = std::fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        } else {
            let _ = std::fs::remove_file(temp_path);
        }
    }

    fn key(pr: &PullRequest) -> String {
        format!("{}/{}#{}", pr.owner, pr.repo, pr.number)
    }

    fn path() -> Option<std::path::PathBuf> {
        Some(crate::paths::state_dir()?.join("inbox.json"))
    }

    fn legacy_path() -> Option<std::path::PathBuf> {
        Some(crate::paths::config_dir()?.join("inbox.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_changes_classify_commit_comment_review_and_ci_updates() {
        let baseline = PrSnapshot::test_fixture();
        let mut current = baseline.clone();
        current.head_oid = "new-head".to_string();
        current.comment_count += 1;
        current.status.as_mut().unwrap().review_decision = Some("CHANGES_REQUESTED".to_string());
        current.status.as_mut().unwrap().checks_state = crate::types::ChecksState::Failure;

        let changes = baseline.changes(&current);

        assert!(changes.contains(&PrChange::Commits));
        assert!(changes.contains(&PrChange::Comments));
        assert!(changes.contains(&PrChange::Review));
        assert!(changes.contains(&PrChange::Ci));
    }

    #[test]
    fn first_status_hydration_becomes_baseline_instead_of_unread() {
        let mut baseline = PrSnapshot::test_fixture();
        baseline.status = None;
        let current = PrSnapshot::test_fixture();

        baseline.absorb_first_hydration(&current);

        assert!(baseline.changes(&current).is_empty());
        assert!(baseline.status.is_some());
    }

    fn store_with(keys: &[&str]) -> InboxStore {
        let mut store = InboxStore::default();
        for key in keys {
            store
                .snapshots
                .insert((*key).to_string(), PrSnapshot::test_fixture());
        }
        store
    }

    /// One rui per repository shares this file. A save must not roll back the
    /// entries another process wrote after this one loaded.
    #[test]
    fn saving_merges_with_entries_written_by_another_process() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox.json");

        let mut first = store_with(&["owner/a#1"]);
        first.save_to(&path);

        let mut second = InboxStore::load_from(&path);
        second
            .snapshots
            .insert("owner/b#1".to_string(), PrSnapshot::test_fixture());
        second.save_to(&path);

        // `first` still holds its startup snapshot; saving again must not drop b#1.
        first.save_to(&path);

        let on_disk = InboxStore::load_from(&path);
        assert!(on_disk.snapshots.contains_key("owner/a#1"));
        assert!(on_disk.snapshots.contains_key("owner/b#1"));
    }

    #[test]
    fn a_loaded_store_saves_back_to_the_file_it_came_from() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox.json");

        let mut store = InboxStore::load_from(&path);
        store
            .snapshots
            .insert("owner/a#1".to_string(), PrSnapshot::test_fixture());
        store.save();

        assert!(
            InboxStore::load_from(&path)
                .snapshots
                .contains_key("owner/a#1")
        );
    }

    #[test]
    fn a_store_that_was_never_loaded_has_nowhere_to_save() {
        assert_eq!(InboxStore::default().path, None);
    }

    #[test]
    fn pruning_removes_an_entry_without_suppressing_it_forever() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox.json");

        let mut store = store_with(&["owner/a#5"]);
        store.save_to(&path);

        // PR #5 closed: prune drops it.
        store.retain_repo("owner", "a", &HashSet::new());
        store.save_to(&path);
        assert!(
            !InboxStore::load_from(&path)
                .snapshots
                .contains_key("owner/a#5")
        );

        // #5 reopens and another process records it again.
        let mut other = InboxStore::load_from(&path);
        other
            .snapshots
            .insert("owner/a#5".to_string(), PrSnapshot::test_fixture());
        other.save_to(&path);

        store.save_to(&path);

        assert!(
            InboxStore::load_from(&path)
                .snapshots
                .contains_key("owner/a#5"),
            "a completed prune kept deleting the key on every later save"
        );
    }

    #[test]
    fn load_falls_back_to_legacy_config_path_and_saves_to_state_path() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("config/inbox.json");
        let state = dir.path().join("state/inbox.json");

        let mut legacy_store = store_with(&["owner/a#1"]);
        legacy_store.save_to(&legacy);

        let mut loaded = InboxStore::load_from_with_legacy(&state, Some(&legacy));
        assert!(loaded.snapshots.contains_key("owner/a#1"));

        loaded
            .snapshots
            .insert("owner/a#2".to_string(), PrSnapshot::test_fixture());
        loaded.save();

        let from_state = InboxStore::load_from(&state);
        assert!(from_state.snapshots.contains_key("owner/a#1"));
        assert!(from_state.snapshots.contains_key("owner/a#2"));

        // Once the state file exists, it wins over the legacy file.
        let reloaded = InboxStore::load_from_with_legacy(&state, Some(&legacy));
        assert!(reloaded.snapshots.contains_key("owner/a#2"));
    }
}
