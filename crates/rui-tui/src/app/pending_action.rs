use crate::types::MergeMethod;

use super::{run_agent, run_tasks};

pub(super) enum PendingAction {
    FetchDiff(usize),
    FetchDiffAndLocalCheckout(usize),
    RefreshDiff(usize),
    RefreshPrList,
    PostComment,
    PostMergeComment,
    SubmitReview,
    FetchCommitDiff,
    FetchRawDiff,
    LocalCheckout,
    LaunchCheckout,
    LaunchBackgroundAgent(run_agent::AgentTarget),
    ToggleDraft {
        key: (String, String, u64),
        make_draft: bool,
    },
    SetPrLabels {
        key: (String, String, u64),
        labels: Vec<String>,
    },
    ClosePr(Option<(String, String, u64)>),
    MergePr(MergeRequest),
    EnableAutoMerge(MergeRequest),
    DisableAutoMerge {
        key: (String, String, u64),
    },
    ToggleThreadResolved {
        comment_id: u64,
        thread_node_id: String,
        resolved: bool,
    },
    RequestReviewers {
        owner: String,
        repo: String,
        number: u64,
        reviewers: Vec<String>,
        team_reviewers: Vec<String>,
    },
    RerunCi {
        owner: String,
        repo: String,
        details_urls: Vec<String>,
        failed_only: bool,
    },
    UpdateBranch {
        owner: String,
        repo: String,
        number: u64,
        expected_head_sha: String,
    },
    AddReaction {
        owner: String,
        repo: String,
        target: crate::types::ReactionTarget,
        content: String,
    },
    MinimizeComment {
        node_id: String,
    },
    FetchPrByUrl(String, String, u64),
    LocalReload,
    FetchLineCommit,
}

impl PendingAction {
    pub(super) fn telemetry_name(&self) -> &'static str {
        match self {
            Self::FetchDiff(_) => "fetch_diff",
            Self::FetchDiffAndLocalCheckout(_) => "fetch_diff_and_local_checkout",
            Self::RefreshDiff(_) => "refresh_diff",
            Self::RefreshPrList => "refresh_pr_list",
            Self::PostComment => "post_comment",
            Self::PostMergeComment => "post_merge_comment",
            Self::SubmitReview => "submit_review",
            Self::FetchCommitDiff => "fetch_commit_diff",
            Self::FetchRawDiff => "fetch_raw_diff",
            Self::LocalCheckout => "local_checkout",
            Self::LaunchCheckout => "launch_checkout",
            Self::LaunchBackgroundAgent(_) => "launch_background_agent",
            Self::ToggleDraft { .. } => "toggle_draft",
            Self::SetPrLabels { .. } => "set_pr_labels",
            Self::ClosePr(_) => "close_pr",
            Self::MergePr(_) => "merge_pr",
            Self::EnableAutoMerge(_) => "enable_auto_merge",
            Self::DisableAutoMerge { .. } => "disable_auto_merge",
            Self::ToggleThreadResolved { .. } => "toggle_thread_resolved",
            Self::RequestReviewers { .. } => "request_reviewers",
            Self::RerunCi { .. } => "rerun_ci",
            Self::UpdateBranch { .. } => "update_branch",
            Self::AddReaction { .. } => "add_reaction",
            Self::MinimizeComment { .. } => "minimize_comment",
            Self::FetchPrByUrl(..) => "fetch_pr_by_url",
            Self::LocalReload => "local_reload",
            Self::FetchLineCommit => "fetch_line_commit",
        }
    }

    pub(super) fn starts_github_mutation(&self) -> bool {
        matches!(
            self,
            Self::PostComment
                | Self::PostMergeComment
                | Self::SubmitReview
                | Self::ToggleDraft { .. }
                | Self::SetPrLabels { .. }
                | Self::ClosePr(_)
                | Self::MergePr(_)
                | Self::EnableAutoMerge(_)
                | Self::DisableAutoMerge { .. }
                | Self::ToggleThreadResolved { .. }
                | Self::RequestReviewers { .. }
                | Self::RerunCi { .. }
                | Self::UpdateBranch { .. }
                | Self::AddReaction { .. }
                | Self::MinimizeComment { .. }
        )
    }

    pub(super) fn can_queue_github_mutation(&self) -> bool {
        matches!(
            self,
            Self::ToggleDraft { .. }
                | Self::SetPrLabels { .. }
                | Self::MergePr(_)
                | Self::EnableAutoMerge(_)
                | Self::DisableAutoMerge { .. }
                | Self::RequestReviewers { .. }
                | Self::RerunCi { .. }
                | Self::UpdateBranch { .. }
                | Self::AddReaction { .. }
                | Self::MinimizeComment { .. }
        )
    }

    pub(super) fn uses_diff_task(&self) -> bool {
        matches!(
            self,
            Self::FetchDiff(_)
                | Self::FetchDiffAndLocalCheckout(_)
                | Self::RefreshDiff(_)
                | Self::PostComment
                | Self::PostMergeComment
                | Self::SubmitReview
        )
    }

    pub(super) fn starts_exclusive_operation(&self) -> bool {
        self.starts_github_mutation()
            || matches!(
                self,
                Self::FetchCommitDiff
                    | Self::FetchDiffAndLocalCheckout(_)
                    | Self::LocalCheckout
                    | Self::LaunchCheckout
                    | Self::LaunchBackgroundAgent(_)
                    | Self::LocalReload
            )
    }
}

pub(super) struct MergeRequest {
    pub(super) key: (String, String, u64),
    pub(super) method: MergeMethod,
    pub(super) comment: String,
    pub(super) stack_number: Option<u64>,
    pub(super) stack_dependents: usize,
    pub(super) head_ref_name: String,
    pub(super) stack_sync_pr: Option<(u64, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergePopupMode {
    Single {
        pr: run_tasks::PullRequestKey,
        stack_top: Option<run_tasks::PullRequestKey>,
        merge_stack: bool,
        clear_marks: bool,
    },
    Multiple {
        targets: Vec<run_tasks::PullRequestKey>,
        marked_count: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftConfirmTarget {
    pub(crate) targets: Vec<run_tasks::PullRequestKey>,
    pub(crate) make_draft: bool,
    pub(crate) clear_marks: bool,
}

#[cfg(test)]
mod pending_action_tests {
    use super::PendingAction;

    #[test]
    fn telemetry_name_excludes_action_payloads() {
        let action =
            PendingAction::FetchPrByUrl("secret-owner".to_string(), "private-repo".to_string(), 42);

        assert_eq!(action.telemetry_name(), "fetch_pr_by_url");
    }

    #[test]
    fn github_mutations_are_distinct_from_background_fetches() {
        assert!(PendingAction::PostComment.starts_github_mutation());
        assert!(
            PendingAction::RerunCi {
                owner: String::new(),
                repo: String::new(),
                details_urls: Vec::new(),
                failed_only: true,
            }
            .starts_github_mutation()
        );
        assert!(!PendingAction::FetchDiff(0).starts_github_mutation());
        assert!(!PendingAction::RefreshPrList.starts_github_mutation());
    }

    #[test]
    fn comment_mutations_share_the_diff_task_slot() {
        assert!(PendingAction::PostComment.uses_diff_task());
        assert!(PendingAction::SubmitReview.uses_diff_task());
        assert!(PendingAction::FetchDiff(0).uses_diff_task());
        assert!(
            !PendingAction::ToggleDraft {
                key: ("owner".into(), "repo".into(), 1),
                make_draft: false,
            }
            .uses_diff_task()
        );
    }

    #[test]
    fn local_worktree_changes_are_exclusive_operations() {
        assert!(PendingAction::LocalCheckout.starts_exclusive_operation());
        assert!(PendingAction::LocalReload.starts_exclusive_operation());
        assert!(PendingAction::FetchCommitDiff.starts_exclusive_operation());
        assert!(PendingAction::PostComment.starts_exclusive_operation());
        assert!(!PendingAction::FetchDiff(0).starts_exclusive_operation());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveOperation {
    PostingComment,
    SubmittingReview,
    MergingPullRequest,
    EnablingAutoMerge,
    DisablingAutoMerge,
    ClosingPullRequest,
    ChangingDraftStatus { make_draft: bool },
    UpdatingLabels,
    UpdatingThread { resolved: bool },
    RequestingReview,
    RerunningCi,
    UpdatingBranch,
    AddingReaction,
    MinimizingComment,
    PreparingWorktree,
    PreparingLaunchWorktree,
    LoadingWorktreeDiff,
    RefreshingLocalChanges,
}

impl ActiveOperation {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::PostingComment => "Posting comment",
            Self::SubmittingReview => "Submitting review",
            Self::MergingPullRequest => "Merging PR",
            Self::EnablingAutoMerge => "Enabling Auto Merge",
            Self::DisablingAutoMerge => "Disabling Auto Merge",
            Self::ClosingPullRequest => "Closing PR",
            Self::ChangingDraftStatus { make_draft: true } => "Converting to draft",
            Self::ChangingDraftStatus { make_draft: false } => "Marking as ready",
            Self::UpdatingLabels => "Updating labels",
            Self::UpdatingThread { resolved: true } => "Resolving thread",
            Self::UpdatingThread { resolved: false } => "Reopening thread",
            Self::RequestingReview => "Requesting review",
            Self::RerunningCi => "Rerunning CI",
            Self::UpdatingBranch => "Updating branch",
            Self::AddingReaction => "Adding reaction",
            Self::MinimizingComment => "Minimizing comment",
            Self::PreparingWorktree | Self::PreparingLaunchWorktree => "Preparing worktree",
            Self::LoadingWorktreeDiff => "Loading local diff",
            Self::RefreshingLocalChanges => "Refreshing local changes",
        }
    }

    pub(super) fn completes_with_diff(self) -> bool {
        matches!(self, Self::PostingComment | Self::SubmittingReview)
    }

    pub(crate) fn blocks_input(self) -> bool {
        matches!(self, Self::LoadingWorktreeDiff)
    }

    pub(super) fn is_local_checkout(self) -> bool {
        matches!(
            self,
            Self::PreparingWorktree | Self::PreparingLaunchWorktree | Self::LoadingWorktreeDiff
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PostCheckoutAction {
    Agent,
    Editor,
    EditorAtCursor { base_side: bool },
    Shell,
}

#[cfg(test)]
mod active_operation_tests {
    use super::ActiveOperation;

    #[test]
    fn github_operations_have_action_specific_progress_labels() {
        assert_eq!(ActiveOperation::PostingComment.label(), "Posting comment");
        assert_eq!(
            ActiveOperation::SubmittingReview.label(),
            "Submitting review"
        );
        assert_eq!(ActiveOperation::MergingPullRequest.label(), "Merging PR");
        assert_eq!(
            ActiveOperation::EnablingAutoMerge.label(),
            "Enabling Auto Merge"
        );
        assert_eq!(ActiveOperation::ClosingPullRequest.label(), "Closing PR");
        assert_eq!(
            ActiveOperation::ChangingDraftStatus { make_draft: true }.label(),
            "Converting to draft"
        );
        assert_eq!(
            ActiveOperation::ChangingDraftStatus { make_draft: false }.label(),
            "Marking as ready"
        );
        assert_eq!(
            ActiveOperation::UpdatingThread { resolved: true }.label(),
            "Resolving thread"
        );
        assert_eq!(
            ActiveOperation::UpdatingThread { resolved: false }.label(),
            "Reopening thread"
        );
        assert_eq!(
            ActiveOperation::RequestingReview.label(),
            "Requesting review"
        );
        assert_eq!(ActiveOperation::RerunningCi.label(), "Rerunning CI");
        assert_eq!(ActiveOperation::AddingReaction.label(), "Adding reaction");
        assert_eq!(
            ActiveOperation::MinimizingComment.label(),
            "Minimizing comment"
        );
        assert_eq!(
            ActiveOperation::PreparingWorktree.label(),
            "Preparing worktree"
        );
        assert_eq!(
            ActiveOperation::LoadingWorktreeDiff.label(),
            "Loading local diff"
        );
        assert_eq!(
            ActiveOperation::RefreshingLocalChanges.label(),
            "Refreshing local changes"
        );
    }

    #[test]
    fn only_comment_operations_complete_with_diff_refresh() {
        assert!(ActiveOperation::PostingComment.completes_with_diff());
        assert!(ActiveOperation::SubmittingReview.completes_with_diff());
        assert!(!ActiveOperation::AddingReaction.completes_with_diff());
        assert!(!ActiveOperation::MergingPullRequest.completes_with_diff());
    }

    #[test]
    fn local_diff_loading_blocks_input_but_preparation_does_not() {
        assert!(!ActiveOperation::PostingComment.blocks_input());
        assert!(!ActiveOperation::MergingPullRequest.blocks_input());
        assert!(!ActiveOperation::PreparingWorktree.blocks_input());
        assert!(ActiveOperation::LoadingWorktreeDiff.blocks_input());
        assert!(!ActiveOperation::PreparingLaunchWorktree.blocks_input());
        assert!(!ActiveOperation::RefreshingLocalChanges.blocks_input());
    }
}
