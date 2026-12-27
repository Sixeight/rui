use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static SESSION_WRITE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SessionStore {
    /// key: "owner/repo#pr_number"
    pub sessions: HashMap<String, PrSession>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrSession {
    pub viewed_files: HashSet<String>,
    pub file_index: usize,
    pub scroll: usize,
    pub cursor: usize,
    pub head_sha: Option<String>,
}

impl SessionStore {
    pub fn load() -> Self {
        let path = Self::session_path();
        let legacy = Self::legacy_session_path();
        Self::load_from_with_legacy(&path, legacy.as_deref())
    }

    fn load_from_with_legacy(path: &std::path::Path, legacy: Option<&std::path::Path>) -> Self {
        let source = if path.exists() {
            Some(path)
        } else {
            legacy.filter(|legacy_path| legacy_path.exists())
        };
        let mut store: Self = source
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|content| serde_json::from_str(&content).ok())
            .unwrap_or_default();
        store.path = Some(path.to_path_buf());
        store
    }

    fn load_from(path: &std::path::Path) -> Self {
        Self::load_from_with_legacy(path, None)
    }

    pub fn save(&self) {
        if let Some(path) = &self.path {
            self.save_to(path);
        }
    }

    /// Merge into whatever is on disk rather than replacing it.
    ///
    /// The store is read once at startup and written whole, so two rui
    /// processes — one per repository or worktree — would each write back a
    /// snapshot that predates the other's entries, and the later write would
    /// drop them.
    fn save_to(&self, path: &std::path::Path) {
        let Some(parent) = path.parent() else {
            return;
        };
        let mut merged = Self::load_from(path);
        for (key, session) in &self.sessions {
            merged.sessions.insert(key.clone(), session.clone());
        }
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let Ok(json) = serde_json::to_vec_pretty(&merged) else {
            return;
        };
        let write_id = SESSION_WRITE_ID.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(
            "session.json.{}.{write_id}.tmp",
            std::process::id()
        ));
        let Ok(mut file) = std::fs::File::create(&temp_path) else {
            return;
        };
        if file.write_all(&json).is_ok()
            && file.sync_all().is_ok()
            && std::fs::rename(&temp_path, path).is_ok()
        {
            if let Ok(dir) = std::fs::File::open(parent) {
                let _ = dir.sync_all();
            }
        } else {
            let _ = std::fs::remove_file(temp_path);
        }
    }

    pub fn get(&self, key: &str) -> Option<&PrSession> {
        self.sessions.get(key)
    }

    pub fn upsert(&mut self, key: String, session: PrSession) {
        self.sessions.insert(key, session);
    }

    fn session_path() -> PathBuf {
        rui_core::paths::state_dir()
            .unwrap_or_else(|| PathBuf::from(".local/state/rui"))
            .join("session.json")
    }

    fn legacy_session_path() -> Option<PathBuf> {
        Some(rui_core::paths::config_dir()?.join("session.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(scroll: usize) -> PrSession {
        PrSession {
            viewed_files: HashSet::new(),
            file_index: 0,
            scroll,
            cursor: 0,
            head_sha: None,
        }
    }

    /// Two rui processes each hold a snapshot taken at their own startup. The
    /// one that saves last must not roll back the other's entries.
    #[test]
    fn concurrent_saves_keep_every_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");

        // Both processes start from the same (empty) file.
        let mut first = SessionStore::load_from(&path);
        let mut second = SessionStore::load_from(&path);

        first.upsert("owner/a#1".to_string(), session(10));
        first.upsert("owner/a#2".to_string(), session(20));
        first.save_to(&path);

        second.upsert("owner/b#1".to_string(), session(30));
        second.save_to(&path);

        let on_disk = SessionStore::load_from(&path);
        assert_eq!(on_disk.sessions.len(), 3);
        assert_eq!(on_disk.get("owner/a#1").unwrap().scroll, 10);
        assert_eq!(on_disk.get("owner/a#2").unwrap().scroll, 20);
        assert_eq!(on_disk.get("owner/b#1").unwrap().scroll, 30);
    }

    #[test]
    fn a_loaded_store_saves_back_to_the_file_it_came_from() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");

        let mut store = SessionStore::load_from(&path);
        store.upsert("owner/a#1".to_string(), session(10));
        store.save();

        assert!(SessionStore::load_from(&path).get("owner/a#1").is_some());
    }

    #[test]
    fn a_store_that_was_never_loaded_has_nowhere_to_save() {
        assert_eq!(SessionStore::default().path, None);
    }

    #[test]
    fn own_entries_win_over_the_stale_copy_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");

        let mut store = SessionStore::load_from(&path);
        store.upsert("owner/a#1".to_string(), session(10));
        store.save_to(&path);

        store.upsert("owner/a#1".to_string(), session(99));
        store.save_to(&path);

        assert_eq!(
            SessionStore::load_from(&path)
                .get("owner/a#1")
                .unwrap()
                .scroll,
            99
        );
    }

    #[test]
    fn load_falls_back_to_legacy_config_path_and_saves_to_state_path() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("config/session.json");
        let state = dir.path().join("state/session.json");

        let mut legacy_store = SessionStore::load_from(&legacy);
        legacy_store.upsert("owner/a#1".to_string(), session(42));
        legacy_store.save();

        let mut loaded = SessionStore::load_from_with_legacy(&state, Some(&legacy));
        assert_eq!(loaded.get("owner/a#1").unwrap().scroll, 42);

        loaded.upsert("owner/a#2".to_string(), session(77));
        loaded.save();

        let from_state = SessionStore::load_from(&state);
        assert_eq!(from_state.get("owner/a#1").unwrap().scroll, 42);
        assert_eq!(from_state.get("owner/a#2").unwrap().scroll, 77);

        let reloaded = SessionStore::load_from_with_legacy(&state, Some(&legacy));
        assert_eq!(reloaded.get("owner/a#2").unwrap().scroll, 77);
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(48))]

            #[test]
            fn session_store_concurrent_merge_preserves_disjoint_keys_and_latest_writes(
                ops in prop::collection::vec(
                    (any::<bool>(), 0u8..8, 0usize..500),
                    1..25,
                ),
            ) {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("session.json");

                let mut proc_a = SessionStore::load_from(&path);
                let mut proc_b = SessionStore::load_from(&path);
                let mut expected_on_disk: HashMap<String, usize> = HashMap::new();

                for (is_a, key_id, scroll) in ops {
                    let key = format!("owner/repo#{key_id}");
                    if is_a {
                        proc_a.upsert(key, session(scroll));
                        proc_a.save_to(&path);
                        for (k, v) in &proc_a.sessions {
                            expected_on_disk.insert(k.clone(), v.scroll);
                        }
                    } else {
                        proc_b.upsert(key, session(scroll));
                        proc_b.save_to(&path);
                        for (k, v) in &proc_b.sessions {
                            expected_on_disk.insert(k.clone(), v.scroll);
                        }
                    }
                }

                let on_disk = SessionStore::load_from(&path);
                prop_assert_eq!(on_disk.sessions.len(), expected_on_disk.len());
                for (k, expected_scroll) in expected_on_disk {
                    prop_assert_eq!(on_disk.get(&k).map(|s| s.scroll), Some(expected_scroll));
                }
            }
        }
    }
}
