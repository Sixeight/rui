use super::*;
#[cfg(test)]
use crate::types::PrMutationSource;

use crate::types::PrMutationChange;

impl App {
    pub(super) fn record_pr_mutation(
        &mut self,
        key: &run_tasks::PullRequestKey,
        change: PrMutationChange,
    ) {
        crate::types::record_pr_mutation(&mut self.local_pr_mutations, key, change);
        self.pr_mutation_revision = self.pr_mutation_revision.wrapping_add(1);
        self.pr_status_generation = self.pr_status_generation.wrapping_add(1);
    }

    pub(super) fn restore_pr_cache(&mut self, cache: github::client::PrCache) {
        self.pull_requests = cache.prs;
        self.pr_list_fetched_at = cache.fetched_at;
        self.pr_list_scope = cache.scope;
        self.local_pr_mutations = cache.local_mutations;
        self.loading = false;
        self.clamp_selection();
    }
}

#[cfg(test)]
mod tests {
    use super::super::run_tasks::{MergeTaskOutcome, MergeTaskResult, StackSyncOutcome};
    use super::*;

    fn app() -> App {
        let mut app = App::new_test(LocalRepo {
            root: PathBuf::from("/tmp/rui-mutation-tests"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.local_mode = true;
        app.pull_requests = vec![pr(1), pr(2)];
        app
    }

    fn pr(number: u64) -> PullRequest {
        PullRequest::for_test("owner", "repo", number)
    }

    fn key(number: u64) -> run_tasks::PullRequestKey {
        ("owner".into(), "repo".into(), number)
    }

    fn merge_result(outcome: MergeTaskOutcome) -> MergeTaskResult {
        MergeTaskResult {
            key: key(1),
            outcome,
            stack_sync: StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        }
    }

    #[test]
    fn pr_history_acknowledges_closure_without_hiding_the_archived_pr() {
        let mut app = app();
        app.pr_list_scope = PrListScope::Mine;
        app.show_pr_history = true;
        app.pull_requests[0].is_author = true;
        app.handle_close_pr_success(&key(1));

        let mut stale = pr(1);
        stale.is_author = true;
        app.handle_pr_list_refresh_result(vec![stale.clone()]);
        assert!(app.pull_requests.is_empty());

        stale.state = crate::types::PrState::Closed;
        app.handle_pr_list_refresh_result(vec![stale]);
        assert_eq!(app.pull_requests.len(), 1);
        assert_eq!(app.pull_requests[0].state, crate::types::PrState::Closed);
        assert_eq!(app.visible_prs().as_ref(), &vec![0]);
    }

    #[test]
    fn stale_refresh_after_close_keeps_pr_removed_and_updates_other_prs() {
        let mut app = app();
        app.handle_close_pr_success(&key(1));
        for _ in 0..2 {
            let mut other = pr(2);
            other.title = "remote update".into();
            app.handle_pr_list_refresh_result(vec![pr(1), other]);
            assert_eq!(app.pull_requests.len(), 1);
            assert_eq!(app.pull_requests[0].number, 2);
            assert_eq!(app.pull_requests[0].title, "remote update");
        }
    }

    #[test]
    fn stale_refresh_after_merge_keeps_pr_removed() {
        for outcome in [
            MergeTaskOutcome::Merged,
            MergeTaskOutcome::MergedInsteadOfAuto,
        ] {
            let mut app = app();
            app.handle_merge_success(merge_result(outcome));
            app.handle_pr_list_refresh_result(vec![pr(1), pr(2)]);
            assert_eq!(app.pull_requests.len(), 1);
            assert_eq!(app.pull_requests[0].number, 2);
        }
    }

    #[test]
    fn stale_refresh_preserves_successful_draft_toggle() {
        let mut app = app();
        app.handle_toggle_draft_success(&key(1), true);
        app.handle_pr_list_refresh_result(vec![pr(1), pr(2)]);
        assert!(app.pull_requests[0].draft);
    }

    #[test]
    fn stale_refresh_preserves_successful_label_update() {
        let mut app = app();
        let updated = vec![crate::types::PrLabel {
            name: "bug".into(),
            color: Some((215, 58, 74)),
        }];
        app.handle_set_pr_labels_success(&key(1), updated.clone());
        assert_eq!(app.pull_requests[0].labels, updated);

        app.handle_pr_list_refresh_result(vec![pr(1), pr(2)]);
        assert_eq!(app.pull_requests[0].labels, updated);
    }

    #[test]
    fn stale_refresh_preserves_successful_auto_merge_change() {
        for (outcome, enabled) in [
            (MergeTaskOutcome::AutoMergeEnabled, true),
            (
                MergeTaskOutcome::AutoMergeDisabled { stack_top_pr: None },
                false,
            ),
        ] {
            let mut app = app();
            app.pull_requests[0].auto_merge_enabled = !enabled;
            app.handle_merge_success(merge_result(outcome));
            let mut stale = pr(1);
            stale.auto_merge_enabled = !enabled;
            app.handle_pr_list_refresh_result(vec![stale, pr(2)]);
            assert_eq!(app.pull_requests[0].auto_merge_enabled, enabled);
        }
    }

    #[test]
    fn removal_is_confirmed_independently_by_each_list_source() {
        for (first, second) in [
            (PrListScope::AllOpen, PrListScope::Involved),
            (PrListScope::Involved, PrListScope::AllOpen),
        ] {
            let mut app = app();
            app.handle_close_pr_success(&key(1));
            app.pr_list_scope = first;
            app.handle_pr_list_refresh_result(vec![pr(2)]);
            app.pr_list_scope = second;
            app.handle_pr_list_refresh_result(vec![pr(1), pr(2)]);
            assert_eq!(app.pull_requests.len(), 1);
            app.handle_pr_list_refresh_result(vec![pr(2)]);
            app.pr_list_scope = PrListScope::Mine;
            app.handle_pr_list_refresh_result(vec![pr(2)]);
            assert!(app.local_pr_mutations.is_empty());

            app.handle_pr_list_refresh_result(vec![pr(1), pr(2)]);
            assert_eq!(app.pull_requests.len(), 2);
        }
    }

    #[test]
    fn latest_successful_toggle_wins_while_other_fields_keep_refreshing() {
        let mut app = app();
        app.handle_toggle_draft_success(&key(1), true);
        app.handle_toggle_draft_success(&key(1), false);
        app.handle_merge_success(merge_result(MergeTaskOutcome::AutoMergeEnabled));

        let mut stale = pr(1);
        stale.draft = true;
        app.handle_pr_list_refresh_result(vec![stale]);
        assert!(!app.pull_requests[0].draft);
        assert!(app.pull_requests[0].auto_merge_enabled);

        app.handle_pr_list_refresh_result(vec![pr(1)]);
        let mut external = pr(1);
        external.draft = true;
        external.title = "updated remotely".into();
        app.handle_pr_list_refresh_result(vec![external]);
        assert!(app.pull_requests[0].draft);
        assert!(app.pull_requests[0].auto_merge_enabled);
        assert_eq!(app.pull_requests[0].title, "updated remotely");
    }

    #[test]
    fn mutation_does_not_affect_same_number_in_another_repository() {
        let mut app = app();
        app.handle_close_pr_success(&key(1));
        app.handle_pr_list_refresh_result(vec![
            pr(1),
            PullRequest::for_test("other", "repo", 1),
            PullRequest::for_test("owner", "other", 1),
        ]);
        assert_eq!(app.pull_requests.len(), 2);
        assert_eq!(app.pull_requests[0].owner, "other");
        assert_eq!(app.pull_requests[1].repo, "other");
    }

    #[test]
    fn empty_cache_restores_removal_protection_before_startup_refresh() {
        let mut original = app();
        original.pull_requests = vec![pr(1)];
        original.pr_list_scope = PrListScope::AllOpen;
        original.handle_close_pr_success(&key(1));
        let cache = github::client::PrCache {
            prs: original.pull_requests,
            fetched_at: 123,
            scope: original.pr_list_scope,
            local_mutations: original.local_pr_mutations,
        };

        let mut restarted = app();
        restarted.restore_pr_cache(cache);
        assert!(restarted.pull_requests.is_empty());
        assert_eq!(restarted.pr_list_fetched_at, 123);
        assert_eq!(restarted.pr_list_scope, PrListScope::AllOpen);
        restarted.handle_pr_list_refresh_result(vec![pr(1)]);
        assert!(restarted.pull_requests.is_empty());
    }

    #[test]
    fn closing_pr_discards_pending_field_updates_from_every_source() {
        let mut app = app();
        app.handle_toggle_draft_success(&key(1), true);
        app.handle_merge_success(merge_result(MergeTaskOutcome::AutoMergeEnabled));
        app.handle_close_pr_success(&key(1));
        assert_eq!(app.local_pr_mutations.len(), 3);
        assert!(app.local_pr_mutations.iter().all(|mutation| {
            mutation.removed
                && mutation.draft.is_none()
                && mutation.auto_merge_enabled.is_none()
                && mutation.source != PrMutationSource::Checks
        }));
    }

    #[test]
    fn stacked_merge_keeps_all_merged_members_removed_during_refresh() {
        let mut app = app();
        let mut lower = pr(2);
        lower.stack_number = Some(1);
        lower.stack_position = Some(1);
        let mut target = pr(1);
        target.stack_number = Some(1);
        target.stack_position = Some(2);
        app.pull_requests = vec![target.clone(), lower.clone(), pr(3)];
        app.handle_merge_success(merge_result(MergeTaskOutcome::Merged));
        app.handle_pr_list_refresh_result(vec![target, lower, pr(3)]);
        assert_eq!(app.pull_requests.len(), 1);
        assert_eq!(app.pull_requests[0].number, 3);
    }

    #[test]
    fn stacked_auto_merge_mutations_survive_stale_refresh_for_covered_members() {
        let mut app = app();
        let mut lower = pr(2);
        lower.stack_number = Some(1);
        lower.stack_position = Some(1);
        let mut target = pr(1);
        target.stack_number = Some(1);
        target.stack_position = Some(2);
        app.pull_requests = vec![target.clone(), lower.clone()];

        app.handle_merge_success(merge_result(MergeTaskOutcome::AutoMergeEnabled));
        app.handle_pr_list_refresh_result(vec![target.clone(), lower.clone()]);
        assert!(app.pull_requests[0].auto_merge_enabled);
        assert!(app.pull_requests[1].auto_merge_enabled);

        app.handle_merge_success(MergeTaskResult {
            key: key(2),
            outcome: MergeTaskOutcome::AutoMergeDisabled {
                stack_top_pr: Some(1),
            },
            stack_sync: StackSyncOutcome::NotNeeded,
            post_merge_warning: None,
        });
        let mut stale_target = target;
        stale_target.auto_merge_enabled = true;
        let mut stale_lower = lower;
        stale_lower.auto_merge_enabled = true;
        app.handle_pr_list_refresh_result(vec![stale_target, stale_lower]);
        assert!(!app.pull_requests[0].auto_merge_enabled);
        assert!(!app.pull_requests[1].auto_merge_enabled);
    }
}
