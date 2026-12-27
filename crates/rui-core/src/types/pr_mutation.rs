use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use super::{PrLabel, PrListScope, PullRequest};

fn labels_match(left: &[PrLabel], right: &[PrLabel]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut left_names: Vec<&str> = left.iter().map(|label| label.name.as_str()).collect();
    let mut right_names: Vec<&str> = right.iter().map(|label| label.name.as_str()).collect();
    left_names.sort_unstable();
    right_names.sort_unstable();
    left_names == right_names
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrMutationSource {
    List(PrListScope),
    Checks,
}

impl Default for PrMutationSource {
    fn default() -> Self {
        Self::List(PrListScope::Involved)
    }
}

fn now_utc_rfc3339() -> Option<String> {
    time::OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .ok()?
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

fn is_newer_than_recorded(pr_updated_at: &str, recorded_at_utc: Option<&str>) -> bool {
    let Some(recorded) = recorded_at_utc else {
        return false;
    };
    if pr_updated_at.is_empty() || recorded.is_empty() {
        return false;
    }
    let Ok(pr_time) = time::OffsetDateTime::parse(
        pr_updated_at,
        &time::format_description::well_known::Rfc3339,
    ) else {
        return false;
    };
    let Ok(recorded_time) =
        time::OffsetDateTime::parse(recorded, &time::format_description::well_known::Rfc3339)
    else {
        return false;
    };
    pr_time > recorded_time
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrMutation {
    pub key: (String, String, u64),
    pub source: PrMutationSource,
    pub removed: bool,
    pub draft: Option<bool>,
    pub auto_merge_enabled: Option<bool>,
    #[serde(default)]
    pub labels: Option<Vec<PrLabel>>,
    #[serde(default)]
    pub recorded_at_utc: Option<String>,
}

pub fn apply_pr_mutations(
    prs: &mut Vec<PullRequest>,
    mutations: &[PrMutation],
    source: PrMutationSource,
) {
    prs.retain_mut(|pr| {
        let Some(mutation) = mutations.iter().find(|mutation| {
            mutation.source == source
                && mutation.key.0 == pr.owner
                && mutation.key.1 == pr.repo
                && mutation.key.2 == pr.number
        }) else {
            return true;
        };
        if mutation.removed {
            return false;
        }
        if let Some(draft) = mutation.draft {
            pr.draft = draft;
        }
        if let Some(enabled) = mutation.auto_merge_enabled {
            pr.auto_merge_enabled = enabled;
        }
        if let Some(labels) = &mutation.labels {
            pr.labels = labels.clone();
        }
        true
    });
}

pub fn reconcile_pr_mutations(
    prs: &[PullRequest],
    mutations: &mut Vec<PrMutation>,
    owner: &str,
    repo: &str,
    scope: PrListScope,
) {
    mutations.retain_mut(|mutation| {
        if mutation.key.0 != owner || mutation.key.1 != repo {
            return true;
        }
        if scope == PrListScope::AllOpen && mutation.source == PrMutationSource::Checks {
            return prs.iter().any(|pr| {
                pr.owner == mutation.key.0
                    && pr.repo == mutation.key.1
                    && pr.number == mutation.key.2
            });
        }
        if mutation.source != PrMutationSource::List(scope) {
            return true;
        }
        let Some(pr) = prs.iter().find(|pr| {
            pr.owner == mutation.key.0 && pr.repo == mutation.key.1 && pr.number == mutation.key.2
        }) else {
            return !mutation.removed && scope != PrListScope::AllOpen;
        };
        if scope == PrListScope::Mine && pr.state != super::PrState::Open {
            return false;
        }
        if !mutation.removed
            && is_newer_than_recorded(&pr.updated_at, mutation.recorded_at_utc.as_deref())
        {
            mutation.draft = None;
            mutation.auto_merge_enabled = None;
            mutation.labels = None;
            return false;
        }
        if mutation.draft == Some(pr.draft) {
            mutation.draft = None;
        }
        if mutation.auto_merge_enabled == Some(pr.auto_merge_enabled) {
            mutation.auto_merge_enabled = None;
        }
        if mutation
            .labels
            .as_deref()
            .is_some_and(|labels| labels_match(labels, &pr.labels))
        {
            mutation.labels = None;
        }
        mutation.removed
            || mutation.draft.is_some()
            || mutation.auto_merge_enabled.is_some()
            || mutation.labels.is_some()
    });
}

pub fn reconcile_pr_draft_checks(
    prs: &mut [PullRequest],
    mutations: &mut Vec<PrMutation>,
    keys: &HashSet<(String, String, u64, String)>,
) {
    mutations.retain_mut(|mutation| {
        if mutation.source != PrMutationSource::Checks {
            return true;
        }
        let Some(pr) = prs.iter_mut().find(|pr| {
            pr.owner == mutation.key.0 && pr.repo == mutation.key.1 && pr.number == mutation.key.2
        }) else {
            return true;
        };
        let hydrated = keys.iter().any(|key| {
            pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2 && pr.head_oid == key.3
        });
        if hydrated && let Some(draft) = mutation.draft {
            if draft == pr.draft
                || is_newer_than_recorded(&pr.updated_at, mutation.recorded_at_utc.as_deref())
            {
                mutation.draft = None;
            } else {
                pr.draft = draft;
            }
        }
        mutation.removed
            || mutation.draft.is_some()
            || mutation.auto_merge_enabled.is_some()
            || mutation.labels.is_some()
    });
}

pub enum PrMutationChange {
    Removed,
    Draft(bool),
    AutoMerge(bool),
    Labels(Vec<PrLabel>),
}

pub fn record_pr_mutation(
    mutations: &mut Vec<PrMutation>,
    key: &(String, String, u64),
    change: PrMutationChange,
) {
    if matches!(change, PrMutationChange::Removed) {
        mutations.retain(|mutation| mutation.key != *key);
    }
    let sources = [
        PrMutationSource::List(PrListScope::Involved),
        PrMutationSource::List(PrListScope::AllOpen),
        PrMutationSource::List(PrListScope::Mine),
        PrMutationSource::Checks,
    ];
    let recorded_at_utc = now_utc_rfc3339();
    for source in sources {
        if source == PrMutationSource::Checks && !matches!(change, PrMutationChange::Draft(_)) {
            continue;
        }
        let index = mutations
            .iter()
            .position(|mutation| mutation.key == *key && mutation.source == source)
            .unwrap_or_else(|| {
                mutations.push(crate::types::PrMutation {
                    key: key.clone(),
                    source,
                    ..Default::default()
                });
                mutations.len() - 1
            });
        let mutation = &mut mutations[index];
        mutation.recorded_at_utc = recorded_at_utc.clone();
        match &change {
            PrMutationChange::Removed => {
                mutation.removed = true;
                mutation.draft = None;
                mutation.auto_merge_enabled = None;
                mutation.labels = None;
            }
            PrMutationChange::Draft(draft) => mutation.draft = Some(*draft),
            PrMutationChange::AutoMerge(enabled) => mutation.auto_merge_enabled = Some(*enabled),
            PrMutationChange::Labels(labels) => mutation.labels = Some(labels.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mutation(number: u64) -> PrMutation {
        PrMutation {
            key: ("owner".to_string(), "repo".to_string(), number),
            ..Default::default()
        }
    }

    #[test]
    fn local_removal_wins_over_stale_fetch_without_hiding_other_repositories() {
        let mut prs = vec![
            PullRequest::for_test("owner", "repo", 1),
            PullRequest::for_test("other", "repo", 1),
            PullRequest::for_test("owner", "other", 1),
        ];
        let mutations = vec![PrMutation {
            removed: true,
            ..mutation(1)
        }];

        apply_pr_mutations(
            &mut prs,
            &mutations,
            PrMutationSource::List(PrListScope::Involved),
        );

        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0].owner, "other");
        assert_eq!(prs[1].repo, "other");
        assert_eq!(mutations.len(), 1);
    }

    #[test]
    fn local_fields_win_over_stale_fetch_without_replacing_remote_metadata() {
        let mut prs = vec![PullRequest::for_test("owner", "repo", 1)];
        prs[0].title = "Remote title".to_string();
        let mutations = vec![PrMutation {
            draft: Some(true),
            auto_merge_enabled: Some(true),
            ..mutation(1)
        }];

        apply_pr_mutations(
            &mut prs,
            &mutations,
            PrMutationSource::List(PrListScope::Involved),
        );

        assert!(prs[0].draft);
        assert!(prs[0].auto_merge_enabled);
        assert_eq!(prs[0].title, "Remote title");
    }

    #[test]
    fn matching_remote_fields_are_acknowledged_independently() {
        let mut prs = vec![PullRequest::for_test("owner", "repo", 1)];
        prs[0].draft = true;
        let mut mutations = vec![PrMutation {
            draft: Some(true),
            auto_merge_enabled: Some(true),
            ..mutation(1)
        }];

        reconcile_pr_mutations(&prs, &mut mutations, "owner", "repo", PrListScope::Involved);

        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].draft, None);
        assert_eq!(mutations[0].auto_merge_enabled, Some(true));

        prs[0].auto_merge_enabled = true;
        reconcile_pr_mutations(&prs, &mut mutations, "owner", "repo", PrListScope::Involved);
        assert!(mutations.is_empty());
    }

    #[test]
    fn stale_fields_stay_pending_and_false_values_override_true() {
        let mut prs = vec![PullRequest::for_test("owner", "repo", 1)];
        prs[0].draft = true;
        prs[0].auto_merge_enabled = true;
        let mut mutations = vec![PrMutation {
            draft: Some(false),
            auto_merge_enabled: Some(false),
            ..mutation(1)
        }];

        reconcile_pr_mutations(&prs, &mut mutations, "owner", "repo", PrListScope::Involved);
        apply_pr_mutations(
            &mut prs,
            &mutations,
            PrMutationSource::List(PrListScope::Involved),
        );

        assert_eq!(mutations.len(), 1);
        assert!(!prs[0].draft);
        assert!(!prs[0].auto_merge_enabled);
    }

    #[test]
    fn removal_is_acknowledged_only_by_absence_in_its_repository_and_scope() {
        let mut mutations = vec![PrMutation {
            removed: true,
            ..mutation(1)
        }];

        for (owner, repo, scope) in [
            ("owner", "repo", PrListScope::AllOpen),
            ("other", "repo", PrListScope::Involved),
            ("owner", "other", PrListScope::Involved),
        ] {
            reconcile_pr_mutations(&[], &mut mutations, owner, repo, scope);
            assert_eq!(mutations.len(), 1);
        }
        let prs = vec![PullRequest::for_test("owner", "repo", 1)];
        reconcile_pr_mutations(&prs, &mut mutations, "owner", "repo", PrListScope::Involved);
        assert_eq!(mutations.len(), 1);

        reconcile_pr_mutations(&[], &mut mutations, "owner", "repo", PrListScope::Involved);
        assert!(mutations.is_empty());
    }

    #[test]
    fn absent_fields_remain_pending_for_involved_but_retire_for_all_open() {
        let mutation = PrMutation {
            draft: Some(true),
            auto_merge_enabled: Some(true),
            ..mutation(1)
        };
        let mut mutations = vec![
            mutation.clone(),
            PrMutation {
                source: PrMutationSource::List(PrListScope::AllOpen),
                ..mutation
            },
        ];

        reconcile_pr_mutations(&[], &mut mutations, "owner", "repo", PrListScope::Involved);
        assert_eq!(mutations.len(), 2);

        reconcile_pr_mutations(&[], &mut mutations, "owner", "repo", PrListScope::AllOpen);
        assert_eq!(mutations.len(), 1);
        assert_eq!(
            mutations[0].source,
            PrMutationSource::List(PrListScope::Involved)
        );
    }

    #[test]
    fn confirming_one_scope_keeps_stale_responses_from_other_scope_hidden() {
        let mutation = PrMutation {
            removed: true,
            ..mutation(1)
        };
        let mut mutations = vec![
            mutation.clone(),
            PrMutation {
                source: PrMutationSource::List(PrListScope::AllOpen),
                ..mutation
            },
        ];

        reconcile_pr_mutations(&[], &mut mutations, "owner", "repo", PrListScope::AllOpen);
        assert_eq!(mutations.len(), 1);
        assert_eq!(
            mutations[0].source,
            PrMutationSource::List(PrListScope::Involved)
        );

        let mut stale_prs = vec![PullRequest::for_test("owner", "repo", 1)];
        reconcile_pr_mutations(
            &stale_prs,
            &mut mutations,
            "owner",
            "repo",
            PrListScope::Involved,
        );
        apply_pr_mutations(
            &mut stale_prs,
            &mutations,
            PrMutationSource::List(PrListScope::Involved),
        );
        assert!(stale_prs.is_empty());

        let mut reopened_prs = vec![PullRequest::for_test("owner", "repo", 1)];
        apply_pr_mutations(
            &mut reopened_prs,
            &mutations,
            PrMutationSource::List(PrListScope::AllOpen),
        );
        assert_eq!(reopened_prs.len(), 1);
    }

    #[test]
    fn other_repository_cannot_acknowledge_matching_fields() {
        let mut prs = vec![PullRequest::for_test("owner", "repo", 1)];
        prs[0].draft = true;
        let mut mutations = vec![PrMutation {
            draft: Some(true),
            ..mutation(1)
        }];

        reconcile_pr_mutations(&prs, &mut mutations, "other", "repo", PrListScope::Involved);

        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].draft, Some(true));
    }

    #[test]
    fn list_acknowledgement_keeps_draft_protected_from_stale_checks() {
        let mutation = PrMutation {
            draft: Some(true),
            ..mutation(1)
        };
        let mut mutations = vec![
            mutation.clone(),
            PrMutation {
                source: PrMutationSource::Checks,
                ..mutation
            },
        ];
        let mut prs = vec![PullRequest::for_test("owner", "repo", 1)];
        prs[0].draft = true;
        prs[0].head_oid = "head".to_string();
        let keys = HashSet::from([("owner".into(), "repo".into(), 1, "head".into())]);

        reconcile_pr_mutations(&prs, &mut mutations, "owner", "repo", PrListScope::Involved);
        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].source, PrMutationSource::Checks);

        prs[0].draft = false;
        reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);
        assert!(prs[0].draft);
        assert_eq!(mutations.len(), 1);

        reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);
        assert!(mutations.is_empty());

        prs[0].draft = false;
        reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);
        assert!(!prs[0].draft);
    }

    #[test]
    fn checks_acknowledgement_requires_hydrated_key_and_current_head() {
        let mut prs = vec![PullRequest::for_test("owner", "repo", 1)];
        prs[0].draft = true;
        prs[0].head_oid = "head".to_string();
        let mut mutations = vec![PrMutation {
            source: PrMutationSource::Checks,
            draft: Some(true),
            ..mutation(1)
        }];

        for keys in [
            HashSet::new(),
            HashSet::from([("other".into(), "repo".into(), 1, "head".into())]),
            HashSet::from([("owner".into(), "repo".into(), 1, "previous".into())]),
        ] {
            reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);
            assert_eq!(mutations.len(), 1);
        }

        let keys = HashSet::from([("owner".into(), "repo".into(), 1, "head".into())]);
        reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);
        assert!(mutations.is_empty());
    }

    #[test]
    fn checks_acknowledgement_does_not_retire_list_protection() {
        let mut prs = vec![PullRequest::for_test("owner", "repo", 1)];
        prs[0].draft = true;
        prs[0].head_oid = "head".to_string();
        let mut mutations = vec![PrMutation {
            draft: Some(true),
            ..mutation(1)
        }];
        let keys = HashSet::from([("owner".into(), "repo".into(), 1, "head".into())]);

        reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);

        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].draft, Some(true));
    }

    #[test]
    fn checks_overlay_changes_only_hydrated_prs_at_their_current_head() {
        let mut prs = vec![
            PullRequest::for_test("owner", "repo", 1),
            PullRequest::for_test("owner", "repo", 2),
        ];
        for pr in &mut prs {
            pr.head_oid = "head".to_string();
        }
        let mut mutations = vec![PrMutation {
            source: PrMutationSource::Checks,
            draft: Some(true),
            ..mutation(1)
        }];

        for keys in [
            HashSet::new(),
            HashSet::from([("owner".into(), "repo".into(), 2, "head".into())]),
            HashSet::from([("owner".into(), "repo".into(), 1, "previous".into())]),
        ] {
            reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);
            assert!(!prs[0].draft);
            assert!(!prs[1].draft);
            assert_eq!(mutations.len(), 1);
        }

        let keys = HashSet::from([("owner".into(), "repo".into(), 1, "head".into())]);
        reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);
        assert!(prs[0].draft);
        assert!(!prs[1].draft);
        assert_eq!(mutations.len(), 1);
    }

    #[test]
    fn label_mutation_survives_stale_fetch_and_reconciles_by_label_name_set() {
        let mut mutations = Vec::new();
        let key = ("owner".into(), "repo".into(), 1);
        let updated = vec![
            PrLabel {
                name: "bug".into(),
                color: Some((215, 58, 74)),
            },
            PrLabel {
                name: "docs".into(),
                color: None,
            },
        ];
        record_pr_mutation(
            &mut mutations,
            &key,
            PrMutationChange::Labels(updated.clone()),
        );

        let mut stale = vec![PullRequest::for_test("owner", "repo", 1)];
        reconcile_pr_mutations(
            &stale,
            &mut mutations,
            "owner",
            "repo",
            PrListScope::Involved,
        );
        apply_pr_mutations(
            &mut stale,
            &mutations,
            PrMutationSource::List(PrListScope::Involved),
        );
        assert_eq!(stale[0].labels, updated);

        // Matching remote labels in a different order retire the pending mutation.
        let mut fresh = vec![PullRequest::for_test("owner", "repo", 1)];
        fresh[0].labels = vec![
            PrLabel {
                name: "docs".into(),
                color: Some((0, 117, 202)),
            },
            PrLabel {
                name: "bug".into(),
                color: Some((215, 58, 74)),
            },
        ];
        reconcile_pr_mutations(
            &fresh,
            &mut mutations,
            "owner",
            "repo",
            PrListScope::Involved,
        );
        assert!(
            mutations
                .iter()
                .all(|m| { m.source != PrMutationSource::List(PrListScope::Involved) })
        );
    }

    #[test]
    fn old_mutation_json_without_labels_field_deserializes_cleanly() {
        let json = r#"{"key":["owner","repo",1],"source":{"List":"Involved"},"removed":false,"draft":true,"auto_merge_enabled":null}"#;
        let parsed: PrMutation = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.draft, Some(true));
        assert_eq!(parsed.labels, None);
    }

    #[test]
    fn all_open_absence_also_retires_checks_draft_mutation() {
        let key = ("owner".into(), "repo".into(), 1);
        let mut mutations = Vec::new();
        record_pr_mutation(&mut mutations, &key, PrMutationChange::Draft(true));

        // Even if AllOpen already reconciled its own list entry earlier, a subsequent
        // AllOpen absence still retires the lingering Checks entry.
        let mut draft_pr = PullRequest::for_test("owner", "repo", 1);
        draft_pr.draft = true;
        reconcile_pr_mutations(
            &[draft_pr],
            &mut mutations,
            "owner",
            "repo",
            PrListScope::AllOpen,
        );
        assert!(
            mutations
                .iter()
                .any(|m| m.source == PrMutationSource::Checks)
        );

        reconcile_pr_mutations(&[], &mut mutations, "owner", "repo", PrListScope::AllOpen);

        assert!(
            mutations
                .iter()
                .all(|m| m.source != PrMutationSource::List(PrListScope::AllOpen)
                    && m.source != PrMutationSource::Checks),
            "Checks draft mutation must not leak after AllOpen observes the PR absent: {mutations:?}"
        );
    }

    #[test]
    fn newer_remote_updated_at_retires_lingering_local_field_mutation() {
        let key = ("owner".into(), "repo".into(), 1);
        let mut mutations = Vec::new();
        record_pr_mutation(&mut mutations, &key, PrMutationChange::Draft(true));

        let mut stale = vec![PullRequest::for_test("owner", "repo", 1)];
        stale[0].draft = false;
        stale[0].updated_at = "2020-01-01T00:00:00Z".to_string();
        reconcile_pr_mutations(
            &stale,
            &mut mutations,
            "owner",
            "repo",
            PrListScope::Involved,
        );
        apply_pr_mutations(
            &mut stale,
            &mutations,
            PrMutationSource::List(PrListScope::Involved),
        );
        assert!(stale[0].draft, "stale response must still be overridden");

        let mut fresh_external = vec![PullRequest::for_test("owner", "repo", 1)];
        fresh_external[0].draft = false;
        fresh_external[0].head_oid = "head".to_string();
        fresh_external[0].updated_at = "2999-01-01T00:00:00Z".to_string();
        reconcile_pr_mutations(
            &fresh_external,
            &mut mutations,
            "owner",
            "repo",
            PrListScope::Involved,
        );
        apply_pr_mutations(
            &mut fresh_external,
            &mutations,
            PrMutationSource::List(PrListScope::Involved),
        );
        assert!(
            !fresh_external[0].draft,
            "fresh external update must not be masked by an older local mutation"
        );

        let keys = HashSet::from([("owner".into(), "repo".into(), 1, "head".into())]);
        reconcile_pr_draft_checks(&mut fresh_external, &mut mutations, &keys);
        assert!(
            !fresh_external[0].draft,
            "fresh external checks update must not be masked by an older local draft mutation"
        );
        assert!(
            mutations
                .iter()
                .all(|m| m.source != PrMutationSource::Checks)
        );
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        #[derive(Clone, Debug)]
        enum Step {
            LocalDraft(bool),
            LocalAutoMerge(bool),
            LocalRemove,
            ListRefresh {
                scope_idx: u8,
                present: bool,
                draft: bool,
                auto_merge: bool,
                newer_than_recorded: bool,
                closed: bool,
            },
            ChecksHydrate {
                draft: bool,
                newer_than_recorded: bool,
            },
        }

        fn scope_from_idx(idx: u8) -> PrListScope {
            match idx % 3 {
                0 => PrListScope::Involved,
                1 => PrListScope::AllOpen,
                _ => PrListScope::Mine,
            }
        }

        fn step_strategy() -> impl Strategy<Value = Step> {
            prop_oneof![
                any::<bool>().prop_map(Step::LocalDraft),
                any::<bool>().prop_map(Step::LocalAutoMerge),
                Just(Step::LocalRemove),
                (
                    0u8..3,
                    any::<bool>(),
                    any::<bool>(),
                    any::<bool>(),
                    any::<bool>(),
                    any::<bool>(),
                )
                    .prop_map(
                        |(scope_idx, present, draft, auto_merge, newer_than_recorded, closed)| {
                            Step::ListRefresh {
                                scope_idx,
                                present,
                                draft,
                                auto_merge,
                                newer_than_recorded,
                                closed,
                            }
                        },
                    ),
                (any::<bool>(), any::<bool>()).prop_map(|(draft, newer_than_recorded)| {
                    Step::ChecksHydrate {
                        draft,
                        newer_than_recorded,
                    }
                }),
            ]
        }

        proptest! {
            #[test]
            fn pr_mutation_reconciliation_invariants_hold_under_arbitrary_sequences(
                steps in prop::collection::vec(step_strategy(), 1..40),
            ) {
                let key = ("owner".to_string(), "repo".to_string(), 1u64);
                let mut mutations: Vec<PrMutation> = Vec::new();

                for step in steps {
                    match step {
                        Step::LocalDraft(draft) => {
                            record_pr_mutation(&mut mutations, &key, PrMutationChange::Draft(draft));
                        }
                        Step::LocalAutoMerge(enabled) => {
                            record_pr_mutation(
                                &mut mutations,
                                &key,
                                PrMutationChange::AutoMerge(enabled),
                            );
                        }
                        Step::LocalRemove => {
                            record_pr_mutation(&mut mutations, &key, PrMutationChange::Removed);
                        }
                        Step::ListRefresh {
                            scope_idx,
                            present,
                            draft,
                            auto_merge,
                            newer_than_recorded,
                            closed,
                        } => {
                            let scope = scope_from_idx(scope_idx);
                            let mut prs = Vec::new();
                            if present {
                                let mut pr = PullRequest::for_test("owner", "repo", 1);
                                pr.draft = draft;
                                pr.auto_merge_enabled = auto_merge;
                                pr.state = if closed {
                                    crate::types::PrState::Closed
                                } else {
                                    crate::types::PrState::Open
                                };
                                pr.updated_at = if newer_than_recorded {
                                    "2999-01-01T00:00:00Z".to_string()
                                } else {
                                    "2000-01-01T00:00:00Z".to_string()
                                };
                                prs.push(pr);
                            }
                            let other_owner = PullRequest::for_test("other", "repo", 1);
                            let other_repo = PullRequest::for_test("owner", "other", 1);
                            prs.push(other_owner.clone());
                            prs.push(other_repo.clone());

                            let had_non_removed_for_scope = mutations.iter().any(|m| {
                                m.key == key
                                    && m.source == PrMutationSource::List(scope)
                                    && !m.removed
                            });
                            let had_removed_for_scope = mutations.iter().any(|m| {
                                m.key == key
                                    && m.source == PrMutationSource::List(scope)
                                    && m.removed
                            });

                            reconcile_pr_mutations(&prs, &mut mutations, "owner", "repo", scope);

                            // Invariant 1: No empty mutations remain after reconciliation.
                            for m in &mutations {
                                prop_assert!(
                                    m.removed
                                        || m.draft.is_some()
                                        || m.auto_merge_enabled.is_some()
                                        || m.labels.is_some()
                                );
                            }

                            // Invariant 2: AllOpen absence retires Checks mutations for that PR.
                            if scope == PrListScope::AllOpen && !present {
                                let no_checks = mutations
                                    .iter()
                                    .all(|m| !(m.key == key && m.source == PrMutationSource::Checks));
                                prop_assert!(no_checks, "Checks mutation leaked after AllOpen absence");
                            }

                            let mut applied = prs.clone();
                            apply_pr_mutations(
                                &mut applied,
                                &mutations,
                                PrMutationSource::List(scope),
                            );

                            // Invariant 3: apply_pr_mutations is idempotent.
                            let mut applied_twice = applied.clone();
                            apply_pr_mutations(
                                &mut applied_twice,
                                &mutations,
                                PrMutationSource::List(scope),
                            );
                            prop_assert_eq!(applied.len(), applied_twice.len());
                            for (a, b) in applied.iter().zip(applied_twice.iter()) {
                                prop_assert_eq!(
                                    (&a.owner, &a.repo, a.number, a.draft, a.auto_merge_enabled),
                                    (&b.owner, &b.repo, b.number, b.draft, b.auto_merge_enabled)
                                );
                            }

                            // Invariant 4: Other repositories are never modified or removed.
                            prop_assert!(applied.iter().any(|p| p.owner == "other" && p.repo == "repo" && p.number == 1));
                            prop_assert!(applied.iter().any(|p| p.owner == "owner" && p.repo == "other" && p.number == 1));

                            // Invariant 5: Fresh external updates are not masked by non-removed local mutations.
                            if present && newer_than_recorded && had_non_removed_for_scope && !had_removed_for_scope {
                                let target = applied.iter().find(|p| p.owner == "owner" && p.repo == "repo" && p.number == 1);
                                prop_assert!(target.is_some());
                                let target = target.unwrap();
                                prop_assert_eq!(target.draft, draft);
                                prop_assert_eq!(target.auto_merge_enabled, auto_merge);
                            }
                        }
                        Step::ChecksHydrate {
                            draft,
                            newer_than_recorded,
                        } => {
                            let mut pr = PullRequest::for_test("owner", "repo", 1);
                            pr.draft = draft;
                            pr.head_oid = "head1".to_string();
                            pr.updated_at = if newer_than_recorded {
                                "2999-01-01T00:00:00Z".to_string()
                            } else {
                                "2000-01-01T00:00:00Z".to_string()
                            };
                            let mut prs = vec![pr];
                            let keys = HashSet::from([(
                                "owner".to_string(),
                                "repo".to_string(),
                                1u64,
                                "head1".to_string(),
                            )]);
                            reconcile_pr_draft_checks(&mut prs, &mut mutations, &keys);

                            // No empty mutations remain.
                            for m in &mutations {
                                prop_assert!(
                                    m.removed
                                        || m.draft.is_some()
                                        || m.auto_merge_enabled.is_some()
                                        || m.labels.is_some()
                                );
                            }
                            if newer_than_recorded {
                                prop_assert_eq!(prs[0].draft, draft);
                            }
                        }
                    }
                }
            }
        }
    }
}
