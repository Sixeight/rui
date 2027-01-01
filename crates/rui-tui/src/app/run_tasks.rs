use std::collections::{HashMap, HashSet};

use super::*;

pub(super) type PrListResult = Result<github::client::PrListFetch>;
pub(super) type ChecksHydrationKey = (String, String, u64, String);
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct UnresolvedHydrationKey {
    pub(super) owner: String,
    pub(super) repo: String,
    pub(super) number: u64,
    pub(super) head_oid: String,
    pub(super) updated_at: String,
}
pub(super) type UnresolvedCountsResult = Vec<(UnresolvedHydrationKey, Result<u64>)>;
pub(super) type UnresolvedTask = (JoinHandle<UnresolvedCountsResult>, usize);
pub(super) type PullRequestKey = (String, String, u64);
pub(super) type ChecksTask = (
    JoinHandle<github::client::ChecksRefresh>,
    Vec<PullRequestKey>,
);
pub(super) type DiffResult = Result<(github::client::DiffData, MovedCodeMap, bool)>;
pub(super) type CommentRefreshResult = Result<github::client::CommentRefresh>;
pub(super) type CheckSummaryTask = (
    JoinHandle<Option<Vec<github::client::CheckSummaryPage>>>,
    Vec<String>,
);
pub(super) type CommitDiffResult = Result<(Vec<DiffFile>, MovedCodeMap)>;
pub(super) type RawDiffResult = Result<HashMap<String, DiffFile>>;
pub(super) type FetchPrByUrlResult = Result<crate::types::PullRequest>;
pub(super) type PrDetailsTask = (
    JoinHandle<FetchPrByUrlResult>,
    PullRequestKey,
    String,
    String,
);
pub(super) type PrTitleFetchResult = (String, String, Result<Vec<(u64, String)>>);
pub(super) type LocalCheckoutResult = Result<(Vec<DiffFile>, MovedCodeMap, PathBuf)>;
pub(super) type LocalReloadResult = Result<(
    Vec<DiffFile>,
    MovedCodeMap,
    String,
    Vec<(String, bool)>,
    Vec<(String, bool)>,
    Vec<PrCommit>,
    String,
    String,
)>;
pub(super) type CiAnnotationResult = Option<Vec<crate::pipeline::ci::CiAnnotation>>;
pub(super) type ToggleDraftResult = Result<(PullRequestKey, bool)>;
pub(super) type SetPrLabelsResult = Result<(PullRequestKey, Vec<crate::types::PrLabel>)>;
pub(super) type RepoLabelsResult = Result<Vec<crate::types::PrLabel>>;
pub(super) type ClosePrResult = Result<(PullRequestKey, github::client::ClosePrOutcome)>;
pub(super) type MergePrResult = Result<MergeTaskResult>;
pub(super) type ToggleThreadResult = (PullRequestKey, u64, bool, Result<()>);
pub(super) type GithubMutationResult = Result<String>;
pub(super) type ImageFetchResult = Result<crate::media::RemoteMedia>;
pub(super) type SnippetFetchResult = (String, Result<Vec<String>>);
pub(super) type CiLogFetchResult = (String, Result<String>);
pub(super) type AnnotationResult = Result<(
    super::AnnotatedDiffKey,
    Arc<crate::pipeline::types::AnnotatedDiff>,
    super::BreadcrumbKey,
    Arc<Vec<Option<String>>>,
)>;
pub(super) type LineCommitResult = Option<PrCommit>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeferredDiffAction {
    pub(super) key: PullRequestKey,
    pub(super) local_checkout: bool,
    pub(super) force_full_fetch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MergeTaskOutcome {
    Merged,
    MergedInsteadOfAuto,
    AutoMergeEnabled,
    AutoMergeDisabled { stack_top_pr: Option<u64> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StackSyncOutcome {
    NotNeeded,
    Succeeded,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MergeTaskResult {
    pub(super) key: PullRequestKey,
    pub(super) outcome: MergeTaskOutcome,
    pub(super) stack_sync: StackSyncOutcome,
    pub(super) post_merge_warning: Option<String>,
}

#[derive(Default)]
pub(super) struct BgTasks {
    pub(super) description_summary: Option<JoinHandle<Result<String>>>,
    pub(super) pr_list: Option<(JoinHandle<PrListResult>, usize)>,
    pub(super) pr_list_progress: Option<(std::sync::mpsc::Receiver<Vec<PullRequest>>, usize)>,
    pub(super) closed_section_prs: Option<JoinHandle<Result<Vec<u64>>>>,
    pub(super) pr_details: Option<PrDetailsTask>,
    pub(super) pr_details_retry_after: usize,
    pub(super) diff: Option<(JoinHandle<DiffResult>, (String, String, u64))>,
    pub(super) prefetch: Option<(JoinHandle<DiffResult>, (String, String, u64))>,
    pub(super) prefetch_selection: Option<(PullRequestKey, std::time::Instant)>,
    pub(super) list_prefetch_retry_after: usize,
    pub(super) moved: Option<(JoinHandle<MovedCodeMap>, (String, String, u64))>,
    pub(super) comments: Option<(JoinHandle<CommentRefreshResult>, PullRequestKey)>,
    pub(super) etag: Option<(JoinHandle<github::client::EtagCheckResult>, PullRequestKey)>,
    pub(super) code_owners: Option<super::code_owners::CodeOwnersTask>,
    pub(super) check_summaries: Option<CheckSummaryTask>,
    pub(super) summary_resolved: HashSet<String>,
    pub(super) summary_retry_at: HashMap<String, usize>,
    pub(super) checks: Option<ChecksTask>,
    pub(super) checks_status_generation: usize,
    pub(super) last_failed_checks_refresh: usize,
    pub(super) checks_background_cursor: usize,
    pub(super) checks_refreshed_at: HashMap<ChecksHydrationKey, usize>,
    pub(super) checks_refresh_blocked_until: usize,
    pub(super) unresolved: Option<UnresolvedTask>,
    pub(super) unresolved_refreshed_at: HashMap<UnresolvedHydrationKey, usize>,
    pub(super) unresolved_background_cursor: usize,
    pub(super) commit_diff: Option<(JoinHandle<CommitDiffResult>, PullRequestKey, CommitRange)>,
    pub(super) raw_diff: Option<(JoinHandle<RawDiffResult>, PullRequestKey)>,
    pub(super) fetch_pr_by_url: Option<JoinHandle<FetchPrByUrlResult>>,
    pub(super) pr_titles: Vec<JoinHandle<PrTitleFetchResult>>,
    pub(super) local_checkout: Option<JoinHandle<LocalCheckoutResult>>,
    pub(super) background_agent: Option<(
        JoinHandle<Result<super::background_agent::LaunchedAgent>>,
        super::run_agent::AgentTarget,
    )>,
    pub(super) queued_background_agents: VecDeque<super::run_agent::AgentTarget>,
    pub(super) background_agent_status:
        Option<JoinHandle<Result<super::background_agent::AgentStatusSnapshot>>>,
    pub(super) last_background_agent_check: Option<std::time::Instant>,
    pub(super) background_agent_cleanup:
        Option<JoinHandle<Result<super::background_agent::AgentCleanup>>>,
    pub(super) last_background_agent_merge_check: Option<std::time::Instant>,
    pub(super) one_shot_repo_agent: Option<JoinHandle<Result<String>>>,
    pub(super) agent_prompt_targets:
        Option<JoinHandle<Result<Vec<super::background_agent::AgentSession>>>>,
    pub(super) agent_prompt_send: Option<(JoinHandle<Result<()>>, String)>,
    pub(super) local_reload: Option<JoinHandle<LocalReloadResult>>,
    /// Background CI annotation fetch, keyed by `(owner, repo, head_sha)`.
    pub(super) ci_annotations: Option<(JoinHandle<CiAnnotationResult>, (String, String, String))>,
    pub(super) toggle_draft: Option<JoinHandle<ToggleDraftResult>>,
    pub(super) set_pr_labels: Option<JoinHandle<SetPrLabelsResult>>,
    pub(super) repo_labels: Option<(JoinHandle<RepoLabelsResult>, (String, String))>,
    pub(super) close_pr: Option<JoinHandle<ClosePrResult>>,
    pub(super) merge: Option<JoinHandle<MergePrResult>>,
    pub(super) toggle_thread: Vec<JoinHandle<ToggleThreadResult>>,
    pub(super) github_mutation: Option<JoinHandle<GithubMutationResult>>,
    /// The URL travels next to the handle so a panicked task can still be
    /// attributed and marked failed instead of hanging on "Loading".
    pub(super) images: Vec<(String, JoinHandle<ImageFetchResult>)>,
    pub(super) snippets: Vec<JoinHandle<SnippetFetchResult>>,
    pub(super) ci_logs: Vec<JoinHandle<CiLogFetchResult>>,
    pub(super) annotations: Vec<(JoinHandle<AnnotationResult>, super::AnnotatedDiffKey)>,
    pub(super) line_commit: Option<(JoinHandle<LineCommitResult>, Option<PullRequestKey>, usize)>,
    pub(super) deferred_diff: Option<DeferredDiffAction>,
}

impl BgTasks {
    pub(super) fn has_pending(&self) -> bool {
        self.pr_list.is_some()
            || self.closed_section_prs.is_some()
            || self.pr_details.is_some()
            || self.diff.is_some()
            || self.prefetch.is_some()
            || self.prefetch_selection.is_some()
            || self.moved.is_some()
            || self.comments.is_some()
            || self.etag.is_some()
            || self.code_owners.is_some()
            || self.check_summaries.is_some()
            || self.checks.is_some()
            || self.unresolved.is_some()
            || self.commit_diff.is_some()
            || self.raw_diff.is_some()
            || self.fetch_pr_by_url.is_some()
            || !self.pr_titles.is_empty()
            || self.local_checkout.is_some()
            || self.background_agent.is_some()
            || !self.queued_background_agents.is_empty()
            || self.background_agent_status.is_some()
            || self.background_agent_cleanup.is_some()
            || self.one_shot_repo_agent.is_some()
            || self.agent_prompt_targets.is_some()
            || self.agent_prompt_send.is_some()
            || self.local_reload.is_some()
            || self.ci_annotations.is_some()
            || self.toggle_draft.is_some()
            || self.set_pr_labels.is_some()
            || self.repo_labels.is_some()
            || self.close_pr.is_some()
            || self.merge.is_some()
            || !self.toggle_thread.is_empty()
            || self.github_mutation.is_some()
            || !self.images.is_empty()
            || !self.snippets.is_empty()
            || !self.ci_logs.is_empty()
            || !self.annotations.is_empty()
            || self.line_commit.is_some()
            || self.description_summary.is_some()
            || self.deferred_diff.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::BgTasks;

    #[test]
    fn bg_tasks_starts_with_empty_handles() {
        let tasks = BgTasks::default();
        assert!(!tasks.has_pending());
        assert!(tasks.pr_list.is_none());
        assert!(tasks.diff.is_none());
        assert!(tasks.prefetch.is_none());
        assert!(tasks.comments.is_none());
        assert!(tasks.toggle_thread.is_empty());
        assert!(tasks.github_mutation.is_none());
        assert!(tasks.annotations.is_empty());
        assert!(tasks.ci_logs.is_empty());
    }
}
