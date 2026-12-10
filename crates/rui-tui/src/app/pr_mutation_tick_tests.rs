use super::run_tasks::{BgTasks, MergeTaskOutcome, MergeTaskResult, StackSyncOutcome};
use super::*;

fn app() -> App {
    let mut app = App::new_test(LocalRepo {
        root: PathBuf::from("/tmp/rui-mutation-tick-tests"),
        owner: "owner".into(),
        repo: "repo".into(),
    });
    app.local_mode = true;
    app.loading = false;
    app.pr_list_refresh_after = usize::MAX;
    app.pull_requests = vec![pr(1), pr(2)];
    app
}

fn pr(number: u64) -> PullRequest {
    let mut pr = PullRequest::for_test("owner", "repo", number);
    pr.head_oid = "head".into();
    pr
}

fn key() -> run_tasks::PullRequestKey {
    ("owner".into(), "repo".into(), 1)
}

fn merged(outcome: MergeTaskOutcome) -> MergeTaskResult {
    MergeTaskResult {
        key: key(),
        outcome,
        stack_sync: StackSyncOutcome::NotNeeded,
        post_merge_warning: None,
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

async fn receive_tick(app: &mut App, tasks: &mut BgTasks) {
    tasks.list_prefetch_retry_after = usize::MAX;
    while tasks
        .pr_list
        .as_ref()
        .is_some_and(|(task, _)| !task.is_finished())
        || tasks
            .checks
            .as_ref()
            .is_some_and(|(task, _)| !task.is_finished())
        || tasks
            .close_pr
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        || tasks.merge.as_ref().is_some_and(|task| !task.is_finished())
        || tasks
            .toggle_draft
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    {
        tokio::task::yield_now().await;
    }
    app.handle_tick_event(tasks).await;
    assert!(
        !tasks.has_pending(),
        "tick unexpectedly scheduled more work"
    );
}

async fn receive_list(app: &mut App, tasks: &mut BgTasks, prs: Vec<PullRequest>) {
    tasks.pr_list = Some((
        tokio::spawn(async move {
            Ok(github::client::PrListFetch {
                prs,
                rate_limit: None,
                fetched_at: 42,
                scope: PrListScope::Involved,
            })
        }),
        app.pr_mutation_revision,
    ));
    receive_tick(app, tasks).await;
}

fn checks(draft: bool) -> github::client::ChecksRefresh {
    github::client::ChecksRefresh {
        updates: vec![Some(github::client::ChecksUpdate {
            checks_state: crate::types::ChecksState::Success,
            check_runs: Vec::new(),
            draft,
            conflicting: false,
            mergeable_state: None,
            review_decision: None,
            merge_state_status: None,
            reviewers: Vec::new(),
            review_state: crate::types::ReviewState::Other,
            directly_requested: false,
            head_ref_name: String::new(),
            head_oid: "head".into(),
            required_approving_review_count: 0,
            requires_code_owner_reviews: false,
        })],
        rate_limit: None,
    }
}

#[test]
fn failed_pr_mutations_leave_the_list_and_local_overrides_unchanged() {
    let runtime = runtime();
    for operation in ["close", "merge", "draft"] {
        let mut app = app();
        runtime.block_on(async {
            let mut tasks = BgTasks::default();
            match operation {
                "close" => {
                    tasks.close_pr = Some(tokio::spawn(async { anyhow::bail!("API rejected") }));
                }
                "merge" => {
                    tasks.merge = Some(tokio::spawn(async { anyhow::bail!("API rejected") }));
                }
                "draft" => {
                    tasks.toggle_draft =
                        Some(tokio::spawn(async { anyhow::bail!("API rejected") }));
                }
                _ => unreachable!(),
            }

            receive_tick(&mut app, &mut tasks).await;

            assert!(app.local_pr_mutations.is_empty(), "{operation}");
            assert_eq!(app.pull_requests.len(), 2, "{operation}");
            assert!(!app.pull_requests[0].draft, "{operation}");
            assert_eq!(app.pr_mutation_revision, 0, "{operation}");
            assert!(
                app.flash_message
                    .as_ref()
                    .unwrap()
                    .0
                    .contains("API rejected")
            );
        });
    }
}

#[test]
fn refresh_started_after_close_or_merge_success_cannot_restore_the_pr() {
    let runtime = runtime();
    for close in [true, false] {
        let mut app = app();
        runtime.block_on(async {
            let mut tasks = BgTasks::default();
            if close {
                tasks.close_pr = Some(tokio::spawn(async {
                    Ok((key(), github::client::ClosePrOutcome::BranchDeleted))
                }));
            } else {
                tasks.merge = Some(tokio::spawn(async { Ok(merged(MergeTaskOutcome::Merged)) }));
            }
            receive_tick(&mut app, &mut tasks).await;
            assert_eq!(app.pull_requests.len(), 1);

            for _ in 0..2 {
                let mut other = pr(2);
                other.title = "remote title change".into();
                receive_list(&mut app, &mut tasks, vec![pr(1), other]).await;

                assert_eq!(app.pull_requests.len(), 1);
                assert_eq!(app.pull_requests[0].number, 2);
                assert_eq!(app.pull_requests[0].title, "remote title change");
            }
        });
    }
}

#[test]
fn refresh_started_after_draft_or_auto_merge_success_preserves_the_change() {
    let runtime = runtime();
    for draft in [true, false] {
        let mut app = app();
        runtime.block_on(async {
            let mut tasks = BgTasks::default();
            if draft {
                tasks.toggle_draft = Some(tokio::spawn(async { Ok((key(), true)) }));
            } else {
                tasks.merge = Some(tokio::spawn(async {
                    Ok(merged(MergeTaskOutcome::AutoMergeEnabled))
                }));
            }
            receive_tick(&mut app, &mut tasks).await;
            receive_list(&mut app, &mut tasks, vec![pr(1), pr(2)]).await;

            assert_eq!(app.pull_requests[0].draft, draft);
            assert_eq!(app.pull_requests[0].auto_merge_enabled, !draft);
            assert!(!app.local_pr_mutations.is_empty());
        });
    }
}

#[test]
fn checks_started_after_draft_success_update_ci_without_reverting_draft() {
    let runtime = runtime();
    let mut app = app();
    runtime.block_on(async {
        let mut tasks = BgTasks {
            toggle_draft: Some(tokio::spawn(async { Ok((key(), true)) })),
            ..BgTasks::default()
        };
        receive_tick(&mut app, &mut tasks).await;
        let mutations = app.local_pr_mutations.clone();
        tasks.checks_status_generation = app.pr_status_generation;
        tasks.checks = Some((tokio::spawn(async { checks(false) }), vec![key()]));

        receive_tick(&mut app, &mut tasks).await;

        assert!(app.pull_requests[0].draft);
        assert_eq!(
            app.pull_requests[0].checks_state,
            crate::types::ChecksState::Success
        );
        assert_eq!(app.local_pr_mutations, mutations);
    });
}

#[test]
fn draft_checks_remain_protected_until_checks_confirm_the_local_change() {
    let runtime = runtime();
    let mut app = app();
    runtime.block_on(async {
        let mut tasks = BgTasks {
            toggle_draft: Some(tokio::spawn(async { Ok((key(), true)) })),
            ..BgTasks::default()
        };
        receive_tick(&mut app, &mut tasks).await;
        let mut confirmed = pr(1);
        confirmed.draft = true;
        receive_list(&mut app, &mut tasks, vec![confirmed, pr(2)]).await;
        assert!(!app.local_pr_mutations.iter().any(|mutation| {
            mutation.key == key()
                && mutation.source == crate::types::PrMutationSource::List(PrListScope::Involved)
        }));

        for (remote_draft, displayed_draft, checks_pending) in [
            (false, true, true),
            (true, true, false),
            (false, false, false),
        ] {
            tasks.checks_status_generation = app.pr_status_generation;
            tasks.checks = Some((
                tokio::spawn(async move { checks(remote_draft) }),
                vec![key()],
            ));
            receive_tick(&mut app, &mut tasks).await;

            assert_eq!(app.pull_requests[0].draft, displayed_draft);
            assert_eq!(
                app.local_pr_mutations.iter().any(|mutation| {
                    mutation.key == key()
                        && mutation.source == crate::types::PrMutationSource::Checks
                }),
                checks_pending
            );
        }
    });
}

#[test]
fn checks_started_before_draft_success_cannot_acknowledge_the_mutation() {
    let runtime = runtime();
    let mut app = app();
    runtime.block_on(async {
        let mut tasks = BgTasks {
            toggle_draft: Some(tokio::spawn(async { Ok((key(), true)) })),
            checks_status_generation: app.pr_status_generation,
            checks: Some((tokio::spawn(async { checks(true) }), vec![key()])),
            ..BgTasks::default()
        };

        receive_tick(&mut app, &mut tasks).await;

        assert!(app.pull_requests[0].draft);
        assert_eq!(
            app.pull_requests[0].checks_state,
            crate::types::ChecksState::Unknown
        );
        assert!(
            app.local_pr_mutations
                .iter()
                .all(|mutation| mutation.draft == Some(true))
        );
        assert!(!app.local_pr_mutations.is_empty());
    });
}

#[test]
fn successful_mutation_is_remembered_when_the_target_row_is_already_absent() {
    let runtime = runtime();
    for operation in ["close", "merge", "draft", "auto_merge"] {
        let mut app = app();
        app.pull_requests.remove(0);
        runtime.block_on(async {
            let mut tasks = BgTasks::default();
            match operation {
                "close" => {
                    tasks.close_pr = Some(tokio::spawn(async {
                        Ok((key(), github::client::ClosePrOutcome::BranchDeleted))
                    }));
                }
                "merge" => {
                    tasks.merge =
                        Some(tokio::spawn(async { Ok(merged(MergeTaskOutcome::Merged)) }));
                }
                "draft" => {
                    tasks.toggle_draft = Some(tokio::spawn(async { Ok((key(), true)) }));
                }
                "auto_merge" => {
                    tasks.merge = Some(tokio::spawn(async {
                        Ok(merged(MergeTaskOutcome::AutoMergeEnabled))
                    }));
                }
                _ => unreachable!(),
            }
            receive_tick(&mut app, &mut tasks).await;
            receive_list(&mut app, &mut tasks, vec![pr(1), pr(2)]).await;

            let restored = app.pull_requests.iter().find(|pr| pr.number == 1);
            match operation {
                "close" | "merge" => assert!(restored.is_none(), "{operation}"),
                "draft" => assert!(restored.unwrap().draft),
                "auto_merge" => assert!(restored.unwrap().auto_merge_enabled),
                _ => unreachable!(),
            }
            assert!(
                app.local_pr_mutations
                    .iter()
                    .any(|mutation| mutation.key == key()),
                "{operation}"
            );
        });
    }
}
