use super::*;

pub(super) fn should_defer_moved_detection(
    progressive_load: bool,
    defer_moved_detection: bool,
    changed_files: u64,
    changed_lines: u64,
    large_pr_changed_lines: usize,
    large_pr_changed_files: usize,
) -> bool {
    if !progressive_load || !defer_moved_detection {
        return false;
    }
    changed_files as usize >= large_pr_changed_files
        || changed_lines as usize >= large_pr_changed_lines
}

pub(super) fn moved_policy_by_mode(
    mode: crate::config::PerformanceMode,
    progressive_load: bool,
    defer_moved_detection: bool,
    large_pr_changed_lines: usize,
    large_pr_changed_files: usize,
) -> (bool, bool, usize, usize) {
    match mode {
        crate::config::PerformanceMode::Balanced => (
            progressive_load,
            defer_moved_detection,
            large_pr_changed_lines,
            large_pr_changed_files,
        ),
        crate::config::PerformanceMode::Quality => (
            progressive_load,
            false,
            large_pr_changed_lines,
            large_pr_changed_files,
        ),
        crate::config::PerformanceMode::Speed => (
            true,
            true,
            large_pr_changed_lines.min(2000),
            large_pr_changed_files.min(60),
        ),
    }
}

pub(super) fn should_defer_pr_moved_detection(
    config: &crate::config::Config,
    pr: &PullRequest,
) -> bool {
    let (progressive_load, defer_moved_detection, changed_lines_limit, changed_files_limit) =
        moved_policy_by_mode(
            config.ui.review.performance_mode,
            config.ui.review.progressive_load,
            config.ui.review.defer_moved_detection,
            config.ui.review.large_pr_changed_lines,
            config.ui.review.large_pr_changed_files,
        );
    should_defer_moved_detection(
        progressive_load,
        defer_moved_detection,
        pr.changed_files,
        pr.additions.saturating_add(pr.deletions),
        changed_lines_limit,
        changed_files_limit,
    )
}

pub(super) fn should_skip_automatic_local_diff(
    config: &crate::config::Config,
    pr: &PullRequest,
) -> bool {
    pr.state != crate::types::PrState::Open || should_defer_pr_moved_detection(config, pr)
}

pub(super) fn annotation_jobs_per_redraw(
    mode: crate::config::PerformanceMode,
    annotation_budget_ms: u64,
) -> usize {
    let base = annotation_budget_ms.max(1) as usize;
    match mode {
        crate::config::PerformanceMode::Quality => base.saturating_mul(2),
        crate::config::PerformanceMode::Balanced | crate::config::PerformanceMode::Speed => base,
    }
}

pub(super) fn apply_refresh_metadata_to_pr(pr: &mut PullRequest, data: &github::client::DiffData) {
    if let Some(ref body) = data.pr_body {
        pr.body = body.clone();
    }
    if let Some(ref reactions) = data.pr_reactions {
        pr.reactions = reactions.clone();
    }
    if !data.head_sha.is_empty() {
        pr.head_oid = data.head_sha.clone();
    }
    if !data.head_ref_name.is_empty() {
        pr.head_ref_name = data.head_ref_name.clone();
        pr.base_ref_name = data.base_ref_name.clone();
    }
    if data.changed_files > 0 {
        pr.additions = data.additions;
        pr.deletions = data.deletions;
        pr.changed_files = data.changed_files;
    }
}

pub(super) fn apply_prefetch_metadata_to_matching_pr(
    pull_requests: &mut [PullRequest],
    key: &(String, String, u64),
    data: &github::client::DiffData,
) {
    if let Some(pr) = pull_requests
        .iter_mut()
        .find(|pr| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
    {
        apply_refresh_metadata_to_pr(pr, data);
    }
}

/// Snapshot of the PRs a checks poll targets, compared before and after the
/// update to tell a real change from a poll that confirmed the current state.
pub(super) fn checks_poll_snapshot(
    pull_requests: &[PullRequest],
    pr_keys: &[(String, String, u64)],
) -> Vec<String> {
    pull_requests
        .iter()
        .filter(|pr| {
            pr_keys
                .iter()
                .any(|key| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
        })
        .map(|pr| serde_json::to_string(pr).unwrap_or_default())
        .collect()
}

pub(super) fn apply_checks_updates_to_prs(
    pull_requests: &mut [PullRequest],
    pr_keys: &[(String, String, u64)],
    updates: Vec<Option<github::client::ChecksUpdate>>,
) -> HashSet<super::run_tasks::ChecksHydrationKey> {
    let mut hydrated = HashSet::new();
    for (key, update) in pr_keys.iter().zip(updates) {
        if let Some(update) = update
            && let Some(pr) = pull_requests
                .iter_mut()
                .find(|pr| pr.owner == key.0 && pr.repo == key.1 && pr.number == key.2)
        {
            if !pr.head_oid.is_empty() && pr.head_oid != update.head_oid {
                continue;
            }
            hydrated.insert((key.0.clone(), key.1.clone(), key.2, update.head_oid.clone()));
            github::client::apply_checks_update(pr, update);
        }
    }
    hydrated
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::client::{ChecksUpdate, DiffData};
    use crate::types::{CheckRun, ChecksState, PullRequest, ReviewState};

    fn make_pr(body: &str) -> PullRequest {
        PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number: 1,
            title: "title".to_string(),
            body: body.to_string(),
            author: "author".to_string(),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: "2024-01-01T00:00:00Z".to_string(),
            updated_at: "2024-01-01T00:00:00Z".to_string(),
            closed_at: None,
            checks_state: ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: ReviewState::Other,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: String::new(),
            head_oid: "head-1".to_string(),
            base_ref_name: String::new(),
            stacked_base_ref_name: String::new(),
            stack_number: None,
            stack_size: None,
            stack_position: None,
            additions: 0,
            deletions: 0,
            changed_files: 0,
            directly_requested: false,
            assignees: Vec::new(),
            conflicting: false,
            review_decision: None,
            merge_state_status: None,
            comment_count: 0,
            commit_count: 0,
            review_thread_count: 0,
            unresolved_review_thread_count: 0,
            unresolved_threads_hydrated: false,
            merge_queue_position: None,
            merge_queue_state: None,
            auto_merge_enabled: false,
            required_approving_review_count: 0,
            requires_code_owner_reviews: false,
            reactions: Default::default(),
        }
    }

    fn make_diff_data(body: Option<&str>) -> DiffData {
        DiffData {
            files: Vec::new(),
            viewed: None,
            generated_patterns: Vec::new(),
            documentation_patterns: Vec::new(),
            comments: std::collections::HashMap::new(),
            pr_comments: Vec::new(),
            pr_body: body.map(ToString::to_string),
            pr_reactions: None,
            head_sha: String::new(),
            base_sha: String::new(),
            head_ref_name: String::new(),
            base_ref_name: String::new(),
            additions: 0,
            deletions: 0,
            changed_files: 0,
            commits: Vec::new(),
            last_review_sha: None,
            comment_etag: None,
        }
    }

    #[test]
    fn large_pr_skips_automatic_local_diff() {
        let config = crate::config::Config::default();
        let mut pr = make_pr("");
        pr.additions = 4_881;
        pr.deletions = 2_693;
        pr.changed_files = 17;
        assert!(should_skip_automatic_local_diff(&config, &pr));

        pr.additions = 100;
        pr.deletions = 50;
        pr.changed_files = 2;
        assert!(!should_skip_automatic_local_diff(&config, &pr));
    }

    fn make_checks_update(state: ChecksState, branch: &str) -> ChecksUpdate {
        ChecksUpdate {
            checks_state: state,
            check_runs: vec![CheckRun {
                name: "test".to_string(),
                state,
                status: String::new(),
                details_url: String::new(),
                conclusion: String::new(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            }],
            draft: false,
            conflicting: false,
            mergeable_state: Some("MERGEABLE".to_string()),
            review_decision: Some("APPROVED".to_string()),
            merge_state_status: Some("CLEAN".to_string()),
            reviewers: Vec::new(),
            review_state: ReviewState::Reviewed,
            directly_requested: false,
            head_ref_name: branch.to_string(),
            head_oid: "head-1".to_string(),
            required_approving_review_count: 0,
            requires_code_owner_reviews: false,
        }
    }

    #[test]
    fn should_defer_moved_detection_matches_threshold_cases() {
        let cases = [
            ("progressive off", (false, true, 100, 1000, 3000, 80), false),
            ("file threshold", (true, true, 80, 1000, 3000, 80), true),
            ("line threshold", (true, true, 10, 3000, 3000, 80), true),
            ("small pr", (true, true, 20, 200, 3000, 80), false),
        ];

        for (_, (progressive, defer, files, lines, line_limit, file_limit), expected) in cases {
            assert_eq!(
                should_defer_moved_detection(
                    progressive,
                    defer,
                    files,
                    lines,
                    line_limit,
                    file_limit,
                ),
                expected
            );
        }
    }

    #[test]
    fn moved_policy_by_mode_preserves_mode_contract() {
        let quality = moved_policy_by_mode(
            crate::config::PerformanceMode::Quality,
            true,
            true,
            3000,
            80,
        );
        assert_eq!(quality, (true, false, 3000, 80));

        let speed = moved_policy_by_mode(
            crate::config::PerformanceMode::Speed,
            false,
            false,
            5000,
            120,
        );
        assert_eq!(speed, (true, true, 2000, 60));
    }

    #[test]
    fn annotation_jobs_per_redraw_scales_with_mode() {
        assert_eq!(
            annotation_jobs_per_redraw(crate::config::PerformanceMode::Balanced, 0),
            1
        );
        assert_eq!(
            annotation_jobs_per_redraw(crate::config::PerformanceMode::Quality, 5),
            10
        );
    }

    #[test]
    fn apply_refresh_metadata_updates_body_and_matching_stats() {
        let mut pr = make_pr("old");
        let mut data = make_diff_data(Some("new body"));
        data.head_sha = "head-2".to_string();
        apply_refresh_metadata_to_pr(&mut pr, &data);
        assert_eq!(pr.body, "new body");
        assert_eq!(pr.head_oid, "head-2");

        let mut prs = vec![make_pr("old")];
        let mut stats = make_diff_data(None);
        stats.additions = 12;
        stats.deletions = 3;
        stats.changed_files = 2;

        apply_prefetch_metadata_to_matching_pr(
            &mut prs,
            &("owner".to_string(), "repo".to_string(), 1),
            &stats,
        );

        assert_eq!(prs[0].additions, 12);
        assert_eq!(prs[0].deletions, 3);
        assert_eq!(prs[0].changed_files, 2);
    }

    #[test]
    fn apply_refresh_metadata_replaces_reactions_only_when_fetched() {
        let mut pr = make_pr("old");
        pr.reactions.insert("heart".to_string(), 1);

        apply_refresh_metadata_to_pr(&mut pr, &make_diff_data(None));
        assert_eq!(pr.reactions.get("heart"), Some(&1));

        let mut data = make_diff_data(None);
        data.pr_reactions = Some(HashMap::from([("+1".to_string(), 2)]));
        apply_refresh_metadata_to_pr(&mut pr, &data);
        assert_eq!(pr.reactions, HashMap::from([("+1".to_string(), 2)]));

        data.pr_reactions = Some(HashMap::new());
        apply_refresh_metadata_to_pr(&mut pr, &data);
        assert!(pr.reactions.is_empty());
    }

    #[test]
    fn apply_refresh_metadata_handles_empty_body_and_non_matching_pr() {
        let mut pr = make_pr("old");
        let data = make_diff_data(Some(""));
        apply_refresh_metadata_to_pr(&mut pr, &data);
        assert!(pr.body.is_empty());

        let mut prs = vec![make_pr("old")];
        let mut stats = make_diff_data(None);
        stats.changed_files = 2;

        apply_prefetch_metadata_to_matching_pr(
            &mut prs,
            &("owner".to_string(), "repo".to_string(), 999),
            &stats,
        );

        assert_eq!(prs[0].changed_files, 0);
    }

    #[test]
    fn apply_checks_updates_updates_only_target_pr() {
        let mut prs = vec![make_pr("first"), make_pr("second")];
        prs[0].number = 1;
        prs[1].number = 2;
        let hydrated = apply_checks_updates_to_prs(
            &mut prs,
            &[("owner".to_string(), "repo".to_string(), 2)],
            vec![Some(make_checks_update(
                ChecksState::Success,
                "feature/updated",
            ))],
        );

        assert_eq!(prs[0].checks_state, ChecksState::Unknown);
        assert!(prs[0].check_runs.is_empty());
        assert_eq!(prs[1].checks_state, ChecksState::Success);
        assert_eq!(prs[1].head_ref_name, "feature/updated");
        assert_eq!(prs[1].review_state, ReviewState::Reviewed);
        assert!(hydrated.contains(&(
            "owner".to_string(),
            "repo".to_string(),
            2,
            "head-1".to_string(),
        )));
    }

    #[test]
    fn apply_checks_updates_rejects_a_result_for_an_old_head() {
        let mut prs = vec![make_pr("body")];
        let mut stale = make_checks_update(ChecksState::Success, "feature");
        stale.head_oid = "old-head".to_string();

        let hydrated = apply_checks_updates_to_prs(
            &mut prs,
            &[("owner".to_string(), "repo".to_string(), 1)],
            vec![Some(stale)],
        );

        assert_eq!(prs[0].checks_state, ChecksState::Unknown);
        assert!(prs[0].check_runs.is_empty());
        assert!(hydrated.is_empty());
    }

    #[test]
    fn apply_checks_updates_keeps_conflict_when_mergeability_is_unknown() {
        let mut prs = vec![make_pr("body")];
        prs[0].conflicting = true;
        let mut update = make_checks_update(ChecksState::Success, "feature");
        update.conflicting = false;
        update.mergeable_state = Some("UNKNOWN".to_string());
        update.merge_state_status = Some("UNKNOWN".to_string());
        update.review_decision = None;
        prs[0].review_decision = Some("CHANGES_REQUESTED".to_string());

        apply_checks_updates_to_prs(
            &mut prs,
            &[("owner".to_string(), "repo".to_string(), 1)],
            vec![Some(update)],
        );

        assert!(prs[0].conflicting);
        assert_eq!(prs[0].review_decision.as_deref(), Some("CHANGES_REQUESTED"));
    }
}
