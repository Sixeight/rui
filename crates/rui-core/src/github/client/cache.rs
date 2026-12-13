use crate::types::{PrGroups, PrListScope, PrMutation, PullRequest};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

// Bump on any PullRequest serde-shape change, even when serde(default) would
// read the old cache: defaulted fields can misclassify silently (e.g. a team
// read back as a user gets re-requested through the wrong REST field).
const PR_CACHE_SCHEMA: u32 = 9;
const PR_CACHE_MAX_AGE_SECS: u64 = 6 * 60 * 60;
static PR_CACHE_WRITE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
struct PrCacheEnvelope {
    schema: u32,
    owner: String,
    repo: String,
    fetched_at: u64,
    prs: Vec<PullRequest>,
    #[serde(default)]
    scope: PrListScope,
    #[serde(default)]
    local_mutations: Vec<PrMutation>,
}

#[derive(Serialize)]
struct PrCacheEnvelopeRef<'a> {
    schema: u32,
    owner: &'a str,
    repo: &'a str,
    fetched_at: u64,
    prs: &'a [PullRequest],
    scope: PrListScope,
    local_mutations: &'a [PrMutation],
}

pub struct PrCache {
    pub prs: Vec<PullRequest>,
    pub fetched_at: u64,
    pub scope: PrListScope,
    pub local_mutations: Vec<PrMutation>,
}

pub(crate) fn pr_cache_path(owner: &str, repo: &str) -> Option<std::path::PathBuf> {
    Some(crate::paths::cache_dir()?.join(format!("{owner}_{repo}")))
}

pub fn save_pr_cache(
    owner: &str,
    repo: &str,
    prs: &[PullRequest],
    fetched_at: u64,
    scope: PrListScope,
    local_mutations: &[PrMutation],
) {
    let Some(dir) = pr_cache_path(owner, repo) else {
        return;
    };
    let envelope = PrCacheEnvelopeRef {
        schema: PR_CACHE_SCHEMA,
        owner,
        repo,
        fetched_at,
        prs,
        scope,
        local_mutations,
    };
    write_pr_cache(&dir, "pr_list.json", &envelope);
}

pub(super) fn save_pr_history(
    owner: &str,
    repo: &str,
    username: &str,
    result: &super::PrListFetch,
    durable: bool,
) {
    let Some(dir) = pr_cache_path(owner, repo) else {
        return;
    };
    let envelope = PrCacheEnvelopeRef {
        schema: PR_CACHE_SCHEMA,
        owner,
        repo,
        fetched_at: result.fetched_at,
        prs: &result.prs,
        scope: PrListScope::Mine,
        local_mutations: &[],
    };
    write_pr_cache_with_sync(
        &dir,
        &format!("pr_history_{username}.json"),
        &envelope,
        durable,
    );
}

pub(super) fn load_pr_history(owner: &str, repo: &str, username: &str) -> Option<PrCache> {
    let path = pr_cache_path(owner, repo)?.join(format!("pr_history_{username}.json"));
    let data = std::fs::read_to_string(path).ok()?;
    decode_pr_cache(&data, owner, repo, unix_timestamp())
        .filter(|cache| cache.scope == PrListScope::Mine)
}

fn write_pr_cache(dir: &std::path::Path, filename: &str, value: &impl Serialize) {
    write_pr_cache_with_sync(dir, filename, value, true);
}

fn write_pr_cache_with_sync(
    dir: &std::path::Path,
    filename: &str,
    value: &impl Serialize,
    durable: bool,
) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join(filename);
    let Ok(json) = serde_json::to_vec(value) else {
        return;
    };
    let write_id = PR_CACHE_WRITE_ID.fetch_add(1, Ordering::Relaxed);
    let temp_path = dir.join(format!("{filename}.{}.{write_id}.tmp", std::process::id()));
    let Ok(mut file) = std::fs::File::create(&temp_path) else {
        return;
    };
    if file.write_all(&json).is_ok()
        && (!durable || file.sync_all().is_ok())
        && std::fs::rename(&temp_path, path).is_ok()
    {
        if durable && let Ok(dir) = std::fs::File::open(dir) {
            let _ = dir.sync_all();
        }
    } else {
        let _ = std::fs::remove_file(temp_path);
    }
}

pub fn load_pr_cache(owner: &str, repo: &str) -> Option<PrCache> {
    let path = pr_cache_path(owner, repo)?.join("pr_list.json");
    let data = std::fs::read_to_string(path).ok()?;
    decode_pr_cache(&data, owner, repo, unix_timestamp())
}

fn decode_pr_cache(data: &str, owner: &str, repo: &str, now: u64) -> Option<PrCache> {
    let envelope: PrCacheEnvelope = super::http::parse_json(data).ok()?;
    if envelope.schema != PR_CACHE_SCHEMA
        || envelope.owner != owner
        || envelope.repo != repo
        || envelope.fetched_at > now.saturating_add(5 * 60)
        || (envelope.scope != PrListScope::Mine
            && now.saturating_sub(envelope.fetched_at) > PR_CACHE_MAX_AGE_SECS)
    {
        return None;
    }
    Some(PrCache {
        prs: envelope.prs,
        fetched_at: envelope.fetched_at,
        scope: envelope.scope,
        local_mutations: envelope.local_mutations,
    })
}

fn unix_timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn save_muted_prs(owner: &str, repo: &str, muted: &std::collections::HashSet<u64>) {
    let Some(dir) = pr_cache_path(owner, repo) else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("muted_prs.json");
    let nums: Vec<u64> = muted.iter().copied().collect();
    let Ok(json) = serde_json::to_vec(&nums) else {
        return;
    };
    let write_id = PR_CACHE_WRITE_ID.fetch_add(1, Ordering::Relaxed);
    let temp_path = dir.join(format!(
        "muted_prs.json.{}.{write_id}.tmp",
        std::process::id()
    ));
    let Ok(mut file) = std::fs::File::create(&temp_path) else {
        return;
    };
    if file.write_all(&json).is_ok()
        && file.sync_all().is_ok()
        && std::fs::rename(&temp_path, path).is_ok()
    {
        if let Ok(dir) = std::fs::File::open(&dir) {
            let _ = dir.sync_all();
        }
    } else {
        let _ = std::fs::remove_file(temp_path);
    }
}

pub fn load_muted_prs(owner: &str, repo: &str) -> std::collections::HashSet<u64> {
    let Some(path) = pr_cache_path(owner, repo).map(|d| d.join("muted_prs.json")) else {
        return std::collections::HashSet::new();
    };
    let Ok(data) = std::fs::read_to_string(path) else {
        return std::collections::HashSet::new();
    };
    let nums: Vec<u64> = serde_json::from_str(&data).unwrap_or_default();
    nums.into_iter().collect()
}

pub fn save_pr_groups(owner: &str, repo: &str, groups: &PrGroups) {
    let Some(dir) = pr_cache_path(owner, repo) else {
        return;
    };
    write_pr_cache(&dir, "pr_groups.json", groups);
}

pub fn load_pr_groups(owner: &str, repo: &str) -> PrGroups {
    pr_cache_path(owner, repo)
        .and_then(|dir| std::fs::read_to_string(dir.join("pr_groups.json")).ok())
        .and_then(|data| serde_json::from_str(&data).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope_json(schema: u32, owner: &str, repo: &str, fetched_at: u64) -> String {
        serde_json::json!({
            "schema": schema,
            "owner": owner,
            "repo": repo,
            "fetched_at": fetched_at,
            "prs": []
        })
        .to_string()
    }

    #[test]
    fn pr_history_cache_survives_an_open_list_write_and_a_later_history_update() {
        let dir = tempfile::tempdir().unwrap();
        let history = PrCacheEnvelope {
            schema: PR_CACHE_SCHEMA,
            owner: "owner".into(),
            repo: "repo".into(),
            fetched_at: 100,
            prs: vec![PullRequest::for_test("owner", "repo", 1)],
            scope: PrListScope::Mine,
            local_mutations: Vec::new(),
        };
        write_pr_cache(dir.path(), "pr_history_user.json", &history);
        let open = PrCacheEnvelope {
            scope: PrListScope::Involved,
            prs: Vec::new(),
            ..history
        };
        write_pr_cache(dir.path(), "pr_list.json", &open);
        let data = std::fs::read_to_string(dir.path().join("pr_history_user.json")).unwrap();
        let mut cache = decode_pr_cache(&data, "owner", "repo", 1_000_000).unwrap();
        assert_eq!(cache.prs.len(), 1);
        cache.prs[0].state = crate::types::PrState::Merged;
        let history = PrCacheEnvelope {
            prs: cache.prs,
            scope: PrListScope::Mine,
            fetched_at: 200,
            ..open
        };
        write_pr_cache(dir.path(), "pr_history_user.json", &history);
        let data = std::fs::read_to_string(dir.path().join("pr_history_user.json")).unwrap();
        let cache = decode_pr_cache(&data, "owner", "repo", 1_000_000).unwrap();
        assert_eq!(cache.prs[0].state, crate::types::PrState::Merged);
        assert_eq!(cache.fetched_at, 200);
    }

    #[test]
    fn pr_cache_neutralizes_control_chars_written_before_sanitizing() {
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.title = "\x1b]0;pwned\x07".into();
        let envelope = PrCacheEnvelope {
            schema: PR_CACHE_SCHEMA,
            owner: "owner".into(),
            repo: "repo".into(),
            fetched_at: 100,
            prs: vec![pr],
            scope: PrListScope::Mine,
            local_mutations: Vec::new(),
        };
        let data = serde_json::to_string(&envelope).unwrap();

        let cache = decode_pr_cache(&data, "owner", "repo", 100).unwrap();

        assert_eq!(cache.prs[0].title, "\u{FFFD}]0;pwned\u{FFFD}");
    }

    #[test]
    fn pr_history_cache_outlives_the_open_list_cache() {
        let mut data: serde_json::Value =
            serde_json::from_str(&envelope_json(PR_CACHE_SCHEMA, "owner", "repo", 100)).unwrap();
        data["scope"] = serde_json::to_value(PrListScope::Mine).unwrap();
        assert!(
            decode_pr_cache(&data.to_string(), "owner", "repo", 100 + 365 * 24 * 60 * 60).is_some()
        );
    }

    #[test]
    fn pr_cache_rejects_wrong_schema_or_repository() {
        assert!(
            decode_pr_cache(
                &envelope_json(1, "owner", "repo", 100),
                "owner",
                "repo",
                100
            )
            .is_none()
        );
        assert!(
            decode_pr_cache(
                &envelope_json(PR_CACHE_SCHEMA, "other", "repo", 100),
                "owner",
                "repo",
                100
            )
            .is_none()
        );
    }

    #[test]
    fn pr_cache_rejects_expired_or_partial_data() {
        let expired = envelope_json(PR_CACHE_SCHEMA, "owner", "repo", 100);
        assert!(
            decode_pr_cache(&expired, "owner", "repo", 100 + PR_CACHE_MAX_AGE_SECS + 1).is_none()
        );
        let future = envelope_json(PR_CACHE_SCHEMA, "owner", "repo", 401);
        assert!(decode_pr_cache(&future, "owner", "repo", 100).is_none());
        assert!(decode_pr_cache("{\"schema\":1}", "owner", "repo", 100).is_none());
    }

    #[test]
    fn pr_cache_accepts_a_current_complete_envelope() {
        let data = envelope_json(PR_CACHE_SCHEMA, "owner", "repo", 100);
        let cache = decode_pr_cache(&data, "owner", "repo", 100).unwrap();
        assert!(cache.prs.is_empty());
        assert_eq!(cache.fetched_at, 100);
        assert_eq!(cache.scope, PrListScope::Involved);
        assert!(cache.local_mutations.is_empty());
    }

    #[test]
    fn pr_cache_round_trips_empty_list_with_local_mutations() {
        let mutations = vec![
            PrMutation {
                key: ("owner".to_string(), "repo".to_string(), 42),
                source: crate::types::PrMutationSource::List(PrListScope::AllOpen),
                removed: true,
                ..Default::default()
            },
            PrMutation {
                key: ("owner".to_string(), "repo".to_string(), 43),
                source: crate::types::PrMutationSource::Checks,
                draft: Some(true),
                ..Default::default()
            },
        ];
        let envelope = PrCacheEnvelope {
            schema: PR_CACHE_SCHEMA,
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            fetched_at: 100,
            prs: Vec::new(),
            scope: PrListScope::AllOpen,
            local_mutations: mutations.clone(),
        };

        let data = serde_json::to_string(&envelope).unwrap();
        let cache = decode_pr_cache(&data, "owner", "repo", 100).unwrap();

        assert!(cache.prs.is_empty());
        assert_eq!(cache.fetched_at, 100);
        assert_eq!(cache.scope, PrListScope::AllOpen);
        assert_eq!(cache.local_mutations, mutations);
    }

    #[test]
    fn local_mutations_do_not_extend_cache_lifetime() {
        let mut envelope: serde_json::Value =
            serde_json::from_str(&envelope_json(PR_CACHE_SCHEMA, "owner", "repo", 100)).unwrap();
        envelope["local_mutations"] = serde_json::json!([PrMutation {
            key: ("owner".to_string(), "repo".to_string(), 42),
            draft: Some(false),
            ..Default::default()
        }]);

        assert!(
            decode_pr_cache(
                &envelope.to_string(),
                "owner",
                "repo",
                100 + PR_CACHE_MAX_AGE_SECS + 1,
            )
            .is_none()
        );
    }
}
