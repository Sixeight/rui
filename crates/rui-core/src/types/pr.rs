use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrAttention {
    Respond,
    Fix,
    Ready,
    Waiting,
    Parked,
    Loading,
}

impl PrAttention {
    pub fn label(self) -> &'static str {
        match self {
            Self::Respond => "respond",
            Self::Fix => "fix",
            Self::Ready => "ready",
            Self::Waiting => "waiting",
            Self::Parked => "parked",
            Self::Loading => "loading",
        }
    }

    pub fn sort_rank(self) -> u8 {
        match self {
            Self::Respond => 6,
            Self::Fix => 5,
            Self::Ready => 4,
            Self::Loading => 3,
            Self::Waiting => 2,
            Self::Parked => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewerTurn {
    Unblock,
    Blocked,
}

impl ReviewerTurn {
    pub fn sort_rank(self) -> u8 {
        match self {
            Self::Unblock => 7,
            Self::Blocked => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ReviewState {
    Requested,
    Reviewed,
    Mine,
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PrState {
    #[default]
    Open,
    Closed,
    Merged,
}

impl PrState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ChecksState {
    Success,
    Failure,
    Pending,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ReviewerState {
    Approved,
    ChangesRequested,
    Commented,
    Pending,
    Dismissed,
}

impl ReviewerState {
    pub fn icon(&self) -> &'static str {
        match self {
            ReviewerState::Approved => "✓",
            ReviewerState::ChangesRequested => "✗",
            ReviewerState::Commented => "○",
            ReviewerState::Dismissed => "−",
            ReviewerState::Pending => "○",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewerInfo {
    /// User login, or team slug when `is_team` is set.
    pub login: String,
    pub state: ReviewerState,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub is_team: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckRun {
    pub name: String,
    pub state: ChecksState,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub details_url: String,
    #[serde(default)]
    pub conclusion: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub completed_at: Option<String>,
    #[serde(default)]
    pub output_summary: String,
}

impl CheckRun {
    /// True when this check is actively executing rather than merely queued,
    /// waiting, or pending without having started.
    pub fn is_running(&self) -> bool {
        if self.state != ChecksState::Pending {
            return false;
        }
        if !self.status.is_empty() {
            return self.status == "IN_PROGRESS";
        }
        self.started_at.is_some() && self.completed_at.is_none()
    }

    pub fn sort_priority(&self) -> u8 {
        match self.state {
            ChecksState::Failure => match self.conclusion.as_str() {
                "CANCELLED" => 1,
                _ => 0,
            },
            ChecksState::Pending => {
                if self.status == "WAITING" {
                    2
                } else if self.is_running() {
                    3
                } else {
                    4
                }
            }
            ChecksState::Unknown => 5,
            ChecksState::Success => match self.conclusion.as_str() {
                "NEUTRAL" | "SKIPPED" => 7,
                _ => 6,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullRequest {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    #[serde(default)]
    pub is_author: bool,
    #[serde(default)]
    pub is_assignee: bool,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub closed_at: Option<String>,
    pub checks_state: ChecksState,
    #[serde(default)]
    pub status_hydrated: bool,
    #[serde(default)]
    pub details_hydrated: bool,
    pub labels: Vec<PrLabel>,
    pub review_state: ReviewState,
    #[serde(default)]
    pub state: PrState,
    pub draft: bool,
    pub reviewers: Vec<ReviewerInfo>,
    pub check_runs: Vec<CheckRun>,
    #[serde(default)]
    pub head_ref_name: String,
    #[serde(default)]
    pub head_oid: String,
    #[serde(default)]
    pub base_ref_name: String,
    #[serde(default)]
    pub stacked_base_ref_name: String,
    #[serde(default)]
    pub stack_number: Option<u64>,
    #[serde(default)]
    pub stack_size: Option<u64>,
    #[serde(default)]
    pub stack_position: Option<u64>,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub changed_files: u64,
    #[serde(default)]
    pub directly_requested: bool,
    #[serde(default)]
    pub assignees: Vec<String>,
    #[serde(default)]
    pub conflicting: bool,
    #[serde(default)]
    pub review_decision: Option<String>,
    #[serde(default)]
    pub merge_state_status: Option<String>,
    #[serde(default)]
    pub comment_count: u64,
    #[serde(default)]
    pub commit_count: u64,
    #[serde(default)]
    pub review_thread_count: u64,
    #[serde(default)]
    pub unresolved_review_thread_count: u64,
    #[serde(default)]
    pub unresolved_threads_hydrated: bool,
    #[serde(default)]
    pub merge_queue_position: Option<u64>,
    #[serde(default)]
    pub merge_queue_state: Option<String>,
    #[serde(default)]
    pub auto_merge_enabled: bool,
    #[serde(default)]
    pub required_approving_review_count: u64,
    #[serde(default)]
    pub requires_code_owner_reviews: bool,
    #[serde(skip)]
    pub reactions: std::collections::HashMap<String, u64>,
}

impl PullRequest {
    /// Timestamp used for `updated` sorting and history age display.
    ///
    /// Closed and merged PRs prefer `closed_at` so post-close housekeeping
    /// (e.g. `head_ref_deleted` by a cleanup bot) does not bump long-closed
    /// PRs back to the top.
    pub fn effective_updated_at(&self) -> &str {
        match self.state {
            PrState::Open => self.updated_at.as_str(),
            PrState::Closed | PrState::Merged => self
                .closed_at
                .as_deref()
                .filter(|ts| !ts.is_empty())
                .unwrap_or(self.updated_at.as_str()),
        }
    }

    pub fn preserve_details_from(&mut self, cached: &Self) {
        if self.reactions.is_empty() {
            self.reactions.clone_from(&cached.reactions);
        }
        if !self.details_hydrated
            && cached.details_hydrated
            && self.updated_at == cached.updated_at
            && self.head_oid == cached.head_oid
        {
            self.body = cached.body.clone();
            self.additions = cached.additions;
            self.deletions = cached.deletions;
            self.changed_files = cached.changed_files;
            self.comment_count = cached.comment_count;
            self.commit_count = cached.commit_count;
            self.details_hydrated = true;
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl PullRequest {
    /// Minimal PR carrying only an identity — enough for tests that care about
    /// which PR a piece of state belongs to.
    pub fn for_test(owner: &str, repo: &str, number: u64) -> Self {
        Self {
            owner: owner.to_string(),
            repo: repo.to_string(),
            number,
            title: String::new(),
            body: String::new(),
            author: String::new(),
            is_author: false,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: String::new(),
            updated_at: String::new(),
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
            head_oid: String::new(),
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
}

impl PullRequest {
    /// Reviewers eligible for a review re-request, split into (user logins,
    /// team slugs). The REST API rejects the whole request if a team slug is
    /// sent in the users field, so the two must stay separate.
    pub fn rerequest_targets(&self) -> (Vec<String>, Vec<String>) {
        let mut users = Vec::new();
        let mut teams = Vec::new();
        for reviewer in self.reviewers.iter().filter(|r| !r.is_bot) {
            if reviewer.is_team {
                teams.push(reviewer.login.clone());
            } else {
                users.push(reviewer.login.clone());
            }
        }
        (users, teams)
    }
}

/// Parent/child links inferred from GitHub's official stack data
/// (`stack_number` + `stack_position`), falling back to the base/head-ref
/// heuristic (`legacy_stack_parent_indices`) for PRs the official data
/// doesn't cover (manual base-chaining, or a stack GitHub hasn't populated).
pub fn stack_parent_indices(
    indices: &[usize],
    pull_requests: &[PullRequest],
) -> HashMap<usize, usize> {
    let mut result = HashMap::new();
    let mut covered: HashSet<usize> = HashSet::new();

    let mut by_stack: HashMap<(&str, &str, u64), Vec<usize>> = HashMap::new();
    for &index in indices {
        let pr = &pull_requests[index];
        if let Some(stack_number) = pr.stack_number {
            by_stack
                .entry((pr.owner.as_str(), pr.repo.as_str(), stack_number))
                .or_default()
                .push(index);
        }
    }

    for mut group in by_stack.into_values() {
        group.sort_by_key(|&index| pull_requests[index].stack_position.unwrap_or(0));
        for window in group.windows(2) {
            result.insert(window[1], window[0]);
        }
        covered.extend(&group);
    }

    let fallback_indices: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|index| !covered.contains(index))
        .collect();
    result.extend(legacy_stack_parent_indices(
        &fallback_indices,
        pull_requests,
    ));

    result
}

/// The directly adjacent open PR in a GitHub stack or manual base chain.
///
/// Official positions must be consecutive: an Involved-scoped list can omit
/// stack members, and navigation must not silently skip over an unavailable
/// PR. A manual chain is followed only while its child is unambiguous.
pub fn adjacent_stack_index(
    target: usize,
    position_delta: i64,
    pull_requests: &[PullRequest],
) -> Option<usize> {
    let current = pull_requests.get(target)?;
    if let (Some(stack_number), Some(position)) = (current.stack_number, current.stack_position) {
        let adjacent_position = position.checked_add_signed(position_delta)?;
        return pull_requests.iter().position(|pr| {
            pr.owner == current.owner
                && pr.repo == current.repo
                && pr.stack_number == Some(stack_number)
                && pr.stack_position == Some(adjacent_position)
        });
    }

    let indices = (0..pull_requests.len()).collect::<Vec<_>>();
    let parents = legacy_stack_parent_indices(&indices, pull_requests);
    if position_delta < 0 {
        return parents.get(&target).copied();
    }
    let mut children = parents
        .iter()
        .filter_map(|(&child, &parent)| (parent == target).then_some(child));
    let child = children.next()?;
    children.next().is_none().then_some(child)
}

/// The PRs that the async merge API merges together with `target`: members
/// of the same official stack sitting below it. Legacy base-chained PRs are
/// excluded — those merge one at a time over REST.
pub fn stack_open_members_below(target: usize, prs: &[PullRequest]) -> Vec<usize> {
    let Some(t) = prs.get(target) else {
        return Vec::new();
    };
    let (Some(stack_number), Some(position)) = (t.stack_number, t.stack_position) else {
        return Vec::new();
    };
    prs.iter()
        .enumerate()
        .filter(|(i, pr)| {
            *i != target
                && pr.state == PrState::Open
                && pr.owner == t.owner
                && pr.repo == t.repo
                && pr.stack_number == Some(stack_number)
                && pr.stack_position.is_some_and(|p| p < position)
        })
        .map(|(i, _)| i)
        .collect()
}

/// The lowest open member sitting above `target` in the same official stack.
pub fn stack_next_open_member_above(target: usize, prs: &[PullRequest]) -> Option<usize> {
    stack_open_members_above(target, prs).into_iter().next()
}

/// Open members sitting above `target` in the same official stack, ordered by
/// `stack_position` ascending.
pub fn stack_open_members_above(target: usize, prs: &[PullRequest]) -> Vec<usize> {
    let Some(t) = prs.get(target) else {
        return Vec::new();
    };
    let (Some(stack_number), Some(position)) = (t.stack_number, t.stack_position) else {
        return Vec::new();
    };
    let mut above: Vec<(u64, usize)> = prs
        .iter()
        .enumerate()
        .filter_map(|(i, pr)| {
            let p = pr.stack_position?;
            (i != target
                && pr.state == PrState::Open
                && pr.owner == t.owner
                && pr.repo == t.repo
                && pr.stack_number == Some(stack_number)
                && p > position)
                .then_some((p, i))
        })
        .collect();
    above.sort_unstable();
    above.into_iter().map(|(_, i)| i).collect()
}

/// Collapses batch merge targets so each official stack is merged once through
/// its highest selected member (which merges every lower stack member along
/// with it). Non-official PRs and distinct stacks remain separate in order.
pub fn collapse_official_stack_targets(targets: &[usize], prs: &[PullRequest]) -> Vec<usize> {
    let mut highest_by_stack: HashMap<(&str, &str, u64), (u64, usize)> = HashMap::new();
    for &index in targets {
        let Some(pr) = prs.get(index) else {
            continue;
        };
        if let (Some(stack_number), Some(position)) = (pr.stack_number, pr.stack_position) {
            let key = (pr.owner.as_str(), pr.repo.as_str(), stack_number);
            highest_by_stack
                .entry(key)
                .and_modify(|(best_pos, best_idx)| {
                    if position > *best_pos {
                        *best_pos = position;
                        *best_idx = index;
                    }
                })
                .or_insert((position, index));
        }
    }

    let mut result = Vec::with_capacity(targets.len());
    let mut seen_stacks: HashSet<(&str, &str, u64)> = HashSet::new();
    let mut seen_indices: HashSet<usize> = HashSet::new();
    for &index in targets {
        let Some(pr) = prs.get(index) else {
            continue;
        };
        if let (Some(stack_number), Some(_)) = (pr.stack_number, pr.stack_position) {
            let key = (pr.owner.as_str(), pr.repo.as_str(), stack_number);
            if seen_stacks.insert(key) {
                let (_, best_idx) = highest_by_stack[&key];
                if seen_indices.insert(best_idx) {
                    result.push(best_idx);
                }
            }
        } else if seen_indices.insert(index) {
            result.push(index);
        }
    }
    result
}

/// How many open PRs sit above `target` in its stack — the ones a
/// squash/rebase merge of `target` leaves stranded on rewritten commits.
///
/// For an official stack this reads the stack metadata: GitHub keeps
/// `position`/`size` stable across partial merges (verified against a live
/// half-merged stack), and merges only ever take a prefix of the stack, so
/// everything above an open member is still open and `size - position` is
/// exact — including members missing from the Involved-scoped list. The list
/// walk only serves legacy base-chained PRs.
pub fn stack_dependents_above_count(target: usize, prs: &[PullRequest]) -> usize {
    let Some(pr) = prs.get(target) else {
        return 0;
    };
    if pr.stack_number.is_some()
        && let (Some(size), Some(position)) = (pr.stack_size, pr.stack_position)
    {
        return size.saturating_sub(position) as usize;
    }
    stack_dependents_above(target, prs).len()
}

/// Transitive descendants of `target` in the stack graph.
fn stack_dependents_above(target: usize, prs: &[PullRequest]) -> Vec<usize> {
    let indices: Vec<usize> = (0..prs.len())
        .filter(|&index| prs[index].state == PrState::Open)
        .collect();
    let parents = stack_parent_indices(&indices, prs);
    let mut result = Vec::new();
    let mut frontier = vec![target];
    while let Some(current) = frontier.pop() {
        for (&child, &parent) in &parents {
            // A circular legacy chain (two PRs based on each other's head)
            // would otherwise walk back onto the target itself.
            if parent == current && child != target && !result.contains(&child) {
                result.push(child);
                frontier.push(child);
            }
        }
    }
    result
}

fn legacy_stack_parent_indices(
    indices: &[usize],
    pull_requests: &[PullRequest],
) -> HashMap<usize, usize> {
    let mut pr_by_head = HashMap::new();
    for &index in indices {
        let pr = &pull_requests[index];
        if pr.head_ref_name.is_empty() {
            continue;
        }
        let key = (
            pr.owner.as_str(),
            pr.repo.as_str(),
            pr.head_ref_name.as_str(),
        );
        pr_by_head
            .entry(key)
            .and_modify(|parent| *parent = None)
            .or_insert(Some(index));
    }

    indices
        .iter()
        .filter_map(|&child_index| {
            let child = &pull_requests[child_index];
            let key = (
                child.owner.as_str(),
                child.repo.as_str(),
                child.base_ref_name.as_str(),
            );
            let parent_index = pr_by_head.get(&key).copied().flatten()?;
            (parent_index != child_index).then_some((child_index, parent_index))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrLabel {
    pub name: String,
    pub color: Option<(u8, u8, u8)>,
}

impl PullRequest {
    pub fn full_repo(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// True when CI is overall pending, individual check runs are known, and
    /// none of them are actively running (only queued/waiting/pending checks remain).
    pub fn has_only_pending_checks(&self) -> bool {
        self.checks_state == ChecksState::Pending
            && !self.check_runs.is_empty()
            && !self.check_runs.iter().any(CheckRun::is_running)
    }

    pub fn approved_review_count(&self) -> u64 {
        self.reviewers
            .iter()
            .filter(|reviewer| !reviewer.is_bot && reviewer.state == ReviewerState::Approved)
            .count() as u64
    }

    pub fn attention_flags(&self) -> std::collections::BTreeSet<PrAttention> {
        let mut flags = std::collections::BTreeSet::new();
        if !self.is_author || self.state != PrState::Open {
            return flags;
        }
        if matches!(self.review_decision.as_deref(), Some("CHANGES_REQUESTED"))
            || (self.unresolved_threads_hydrated && self.unresolved_review_thread_count > 0)
        {
            flags.insert(PrAttention::Respond);
        }
        if self.status_hydrated
            && (self.checks_state == ChecksState::Failure
                || self.conflicting
                || matches!(self.merge_state_status.as_deref(), Some("BEHIND" | "DIRTY")))
        {
            flags.insert(PrAttention::Fix);
        }
        if self.is_ready_to_merge() {
            flags.insert(PrAttention::Ready);
        }
        if self.draft || self.auto_merge_enabled || self.merge_queue_position.is_some() {
            flags.insert(PrAttention::Parked);
        } else if !self.status_hydrated || !self.unresolved_threads_hydrated {
            flags.insert(PrAttention::Loading);
        } else if !flags.contains(&PrAttention::Ready) {
            flags.insert(PrAttention::Waiting);
        }
        flags
    }

    pub fn primary_attention(&self) -> Option<PrAttention> {
        self.attention_flags()
            .into_iter()
            .max_by_key(|attention| attention.sort_rank())
    }

    /// Requested of this viewer, open, not a draft, status hydrated.
    /// Pending or unknown checks give `None`, so the plain request mark still applies.
    pub fn reviewer_turn(&self) -> Option<ReviewerTurn> {
        if self.is_author
            || self.review_state != ReviewState::Requested
            || self.state != PrState::Open
            || self.draft
            || !self.status_hydrated
        {
            return None;
        }
        if self.checks_state == ChecksState::Failure
            || self.conflicting
            || matches!(self.merge_state_status.as_deref(), Some("DIRTY"))
        {
            return Some(ReviewerTurn::Blocked);
        }
        (self.checks_state == ChecksState::Success
            && !matches!(self.review_decision.as_deref(), Some("CHANGES_REQUESTED")))
        .then_some(ReviewerTurn::Unblock)
    }

    pub fn is_ready_to_merge(&self) -> bool {
        self.state == PrState::Open
            && self.status_hydrated
            && !self.draft
            && !self.conflicting
            && self.stacked_base_ref_name.is_empty()
            && matches!(self.merge_state_status.as_deref(), Some("CLEAN"))
            && !matches!(
                self.review_decision.as_deref(),
                Some("REVIEW_REQUIRED" | "CHANGES_REQUESTED")
            )
    }
}

#[cfg(test)]
mod reviewer_turn_tests {
    use super::*;

    fn requested_pr() -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.review_state = ReviewState::Requested;
        pr.status_hydrated = true;
        pr.checks_state = ChecksState::Success;
        pr
    }

    #[test]
    fn author_pr_never_has_a_reviewer_turn() {
        let mut pr = requested_pr();
        pr.is_author = true;

        assert_eq!(pr.reviewer_turn(), None);
    }

    #[test]
    fn requested_pr_with_passing_checks_is_the_viewers_to_unblock() {
        assert_eq!(requested_pr().reviewer_turn(), Some(ReviewerTurn::Unblock));
    }

    #[test]
    fn requested_pr_with_changes_requested_is_not_the_viewers_to_unblock() {
        let mut pr = requested_pr();
        pr.review_decision = Some("CHANGES_REQUESTED".to_string());

        assert_eq!(pr.reviewer_turn(), None);
    }

    #[test]
    fn requested_pr_with_failing_checks_is_blocked() {
        let mut pr = requested_pr();
        pr.checks_state = ChecksState::Failure;

        assert_eq!(pr.reviewer_turn(), Some(ReviewerTurn::Blocked));
    }

    #[test]
    fn requested_pr_with_conflicts_is_blocked() {
        let mut pr = requested_pr();
        pr.conflicting = true;

        assert_eq!(pr.reviewer_turn(), Some(ReviewerTurn::Blocked));
    }

    #[test]
    fn requested_pr_with_dirty_merge_state_is_blocked() {
        let mut pr = requested_pr();
        pr.merge_state_status = Some("DIRTY".to_string());

        assert_eq!(pr.reviewer_turn(), Some(ReviewerTurn::Blocked));
    }

    #[test]
    fn requested_pr_with_pending_checks_has_no_reviewer_turn() {
        let mut pr = requested_pr();
        pr.checks_state = ChecksState::Pending;

        assert_eq!(pr.reviewer_turn(), None);
    }

    #[test]
    fn requested_pr_before_status_hydration_has_no_reviewer_turn() {
        let mut pr = requested_pr();
        pr.status_hydrated = false;

        assert_eq!(pr.reviewer_turn(), None);
    }

    #[test]
    fn requested_draft_has_no_reviewer_turn() {
        let mut pr = requested_pr();
        pr.draft = true;

        assert_eq!(pr.reviewer_turn(), None);
    }

    #[test]
    fn closed_requested_pr_has_no_reviewer_turn() {
        let mut pr = requested_pr();
        pr.state = PrState::Closed;

        assert_eq!(pr.reviewer_turn(), None);
    }

    #[test]
    fn pr_not_requested_of_the_viewer_has_no_reviewer_turn() {
        let mut pr = requested_pr();
        pr.review_state = ReviewState::Other;

        assert_eq!(pr.reviewer_turn(), None);
    }

    #[test]
    fn unblock_outranks_every_author_attention_and_blocked_ranks_lowest() {
        assert!(ReviewerTurn::Unblock.sort_rank() > PrAttention::Respond.sort_rank());
        assert_eq!(
            ReviewerTurn::Blocked.sort_rank(),
            PrAttention::Parked.sort_rank()
        );
    }
}

#[cfg(test)]
mod rerequest_targets_tests {
    use super::*;

    fn reviewer(login: &str, is_bot: bool, is_team: bool) -> ReviewerInfo {
        ReviewerInfo {
            login: login.to_string(),
            state: ReviewerState::Approved,
            is_bot,
            is_team,
        }
    }

    #[test]
    fn splits_users_and_teams_and_drops_bots() {
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.reviewers = vec![
            reviewer("alice", false, false),
            reviewer("copilot-pull-request-reviewer", true, false),
            reviewer("frontend", false, true),
        ];

        let (users, teams) = pr.rerequest_targets();
        assert_eq!(users, vec!["alice".to_string()]);
        assert_eq!(teams, vec!["frontend".to_string()]);
    }
}

#[cfg(test)]
mod stack_parent_indices_tests {
    use super::*;

    fn pr_with_stack(number: u64, stack_number: u64, stack_position: u64) -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", number);
        pr.stack_number = Some(stack_number);
        pr.stack_position = Some(stack_position);
        pr
    }

    #[test]
    fn links_official_stack_pairs_by_position() {
        let prs = vec![pr_with_stack(1, 100, 1), pr_with_stack(2, 100, 2)];
        let parents = stack_parent_indices(&[0, 1], &prs);
        assert_eq!(parents.get(&1), Some(&0));
        assert_eq!(parents.get(&0), None);
    }

    #[test]
    fn links_a_three_member_stack_in_position_order() {
        let prs = vec![
            pr_with_stack(1, 100, 1),
            pr_with_stack(2, 100, 2),
            pr_with_stack(3, 100, 3),
        ];
        let parents = stack_parent_indices(&[0, 1, 2], &prs);
        assert_eq!(parents.get(&1), Some(&0));
        assert_eq!(parents.get(&2), Some(&1));
    }

    #[test]
    fn links_the_nearest_visible_member_when_one_is_missing() {
        // position 2 is not in `indices` (filtered out / not fetched); 3
        // should still link to the nearest visible predecessor (1).
        let prs = vec![
            pr_with_stack(1, 100, 1),
            pr_with_stack(2, 100, 2),
            pr_with_stack(3, 100, 3),
        ];
        let parents = stack_parent_indices(&[0, 2], &prs);
        assert_eq!(parents.get(&2), Some(&0));
    }

    #[test]
    fn falls_back_to_legacy_heuristic_when_stack_number_is_absent() {
        let mut parent = PullRequest::for_test("owner", "repo", 1);
        parent.head_ref_name = "parent-branch".to_string();
        let mut child = PullRequest::for_test("owner", "repo", 2);
        child.base_ref_name = "parent-branch".to_string();
        let prs = vec![parent, child];

        let parents = stack_parent_indices(&[0, 1], &prs);
        assert_eq!(parents.get(&1), Some(&0));
    }

    #[test]
    fn mixes_official_and_legacy_links_independently() {
        let mut legacy_parent = PullRequest::for_test("owner", "repo", 10);
        legacy_parent.head_ref_name = "legacy-branch".to_string();
        let mut legacy_child = PullRequest::for_test("owner", "repo", 11);
        legacy_child.base_ref_name = "legacy-branch".to_string();

        let official_parent = pr_with_stack(20, 200, 1);
        let official_child = pr_with_stack(21, 200, 2);

        let prs = vec![legacy_parent, legacy_child, official_parent, official_child];
        let parents = stack_parent_indices(&[0, 1, 2, 3], &prs);
        assert_eq!(parents.get(&1), Some(&0));
        assert_eq!(parents.get(&3), Some(&2));
    }

    #[test]
    fn adjacent_stack_member_uses_position_instead_of_list_order() {
        let prs = vec![
            pr_with_stack(3, 100, 3),
            pr_with_stack(1, 100, 1),
            pr_with_stack(2, 100, 2),
        ];

        assert_eq!(adjacent_stack_index(2, -1, &prs), Some(1));
        assert_eq!(adjacent_stack_index(2, 1, &prs), Some(0));
    }

    #[test]
    fn adjacent_stack_member_does_not_cross_repo_or_skip_a_missing_position() {
        let current = pr_with_stack(1, 100, 1);
        let mut other_repo = pr_with_stack(2, 100, 2);
        other_repo.repo = "other".to_string();
        let skipped = pr_with_stack(3, 100, 3);
        let prs = vec![current, other_repo, skipped];

        assert_eq!(adjacent_stack_index(0, 1, &prs), None);
    }

    #[test]
    fn adjacent_stack_member_follows_an_unambiguous_legacy_chain() {
        let mut parent = PullRequest::for_test("owner", "repo", 1);
        parent.head_ref_name = "parent".to_string();
        let mut child = PullRequest::for_test("owner", "repo", 2);
        child.base_ref_name = "parent".to_string();
        let prs = vec![parent, child];

        assert_eq!(adjacent_stack_index(1, -1, &prs), Some(0));
        assert_eq!(adjacent_stack_index(0, 1, &prs), Some(1));
    }

    #[test]
    fn adjacent_stack_member_does_not_choose_between_legacy_siblings() {
        let mut parent = PullRequest::for_test("owner", "repo", 1);
        parent.head_ref_name = "parent".to_string();
        let mut child_a = PullRequest::for_test("owner", "repo", 2);
        child_a.base_ref_name = "parent".to_string();
        let mut child_b = PullRequest::for_test("owner", "repo", 3);
        child_b.base_ref_name = "parent".to_string();
        let prs = vec![parent, child_a, child_b];

        assert_eq!(adjacent_stack_index(0, 1, &prs), None);
    }
}

#[cfg(test)]
mod stack_member_tests {
    use super::*;

    fn pr_with_stack(number: u64, stack_number: u64, stack_position: u64) -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", number);
        pr.stack_number = Some(stack_number);
        pr.stack_position = Some(stack_position);
        pr
    }

    fn sorted(mut indices: Vec<usize>) -> Vec<usize> {
        indices.sort_unstable();
        indices
    }

    #[test]
    fn below_returns_official_members_with_smaller_position() {
        let prs = vec![
            pr_with_stack(3, 100, 3),
            pr_with_stack(1, 100, 1),
            pr_with_stack(2, 100, 2),
        ];
        assert_eq!(sorted(stack_open_members_below(0, &prs)), vec![1, 2]);
        assert_eq!(sorted(stack_open_members_below(2, &prs)), vec![1]);
        assert_eq!(stack_open_members_below(1, &prs), Vec::<usize>::new());
    }

    #[test]
    fn below_excludes_legacy_chains_and_other_stacks() {
        let mut legacy_parent = PullRequest::for_test("owner", "repo", 10);
        legacy_parent.head_ref_name = "legacy-branch".to_string();
        let mut legacy_child = PullRequest::for_test("owner", "repo", 11);
        legacy_child.base_ref_name = "legacy-branch".to_string();
        let mut other_repo = pr_with_stack(5, 100, 1);
        other_repo.repo = "another".to_string();
        let prs = vec![
            legacy_parent,
            legacy_child,
            other_repo,
            pr_with_stack(6, 100, 2),
        ];

        // Legacy chains merge one PR at a time over REST, so nothing below.
        assert_eq!(stack_open_members_below(1, &prs), Vec::<usize>::new());
        // Same stack number in a different repo is a different stack.
        assert_eq!(stack_open_members_below(3, &prs), Vec::<usize>::new());
    }

    #[test]
    fn above_returns_transitive_official_descendants() {
        let prs = vec![
            pr_with_stack(1, 100, 1),
            pr_with_stack(2, 100, 2),
            pr_with_stack(3, 100, 3),
        ];
        assert_eq!(stack_dependents_above_count(0, &prs), 2);
        assert_eq!(stack_dependents_above_count(1, &prs), 1);
        assert_eq!(stack_dependents_above_count(2, &prs), 0);
    }

    /// With `stack_size` present the count comes off the metadata, so members
    /// missing from the Involved-scoped list still get counted.
    #[test]
    fn above_counts_official_members_missing_from_the_list() {
        let mut bottom = pr_with_stack(1, 100, 1);
        bottom.stack_size = Some(3);
        let prs = vec![bottom];
        assert_eq!(stack_dependents_above_count(0, &prs), 2);
    }

    #[test]
    fn above_includes_legacy_fanout() {
        let mut parent = PullRequest::for_test("owner", "repo", 1);
        parent.head_ref_name = "parent-branch".to_string();
        let mut child_a = PullRequest::for_test("owner", "repo", 2);
        child_a.base_ref_name = "parent-branch".to_string();
        child_a.head_ref_name = "child-a".to_string();
        let mut child_b = PullRequest::for_test("owner", "repo", 3);
        child_b.base_ref_name = "parent-branch".to_string();
        let mut grandchild = PullRequest::for_test("owner", "repo", 4);
        grandchild.base_ref_name = "child-a".to_string();
        let prs = vec![parent, child_a, child_b, grandchild];

        assert_eq!(stack_dependents_above_count(0, &prs), 3);
    }

    /// Two PRs based on each other's head form a cycle; the walk must not
    /// count the target itself as its own dependent.
    #[test]
    fn above_survives_a_circular_legacy_chain() {
        let mut a = PullRequest::for_test("owner", "repo", 1);
        a.head_ref_name = "branch-a".to_string();
        a.base_ref_name = "branch-b".to_string();
        let mut b = PullRequest::for_test("owner", "repo", 2);
        b.head_ref_name = "branch-b".to_string();
        b.base_ref_name = "branch-a".to_string();
        let prs = vec![a, b];

        assert_eq!(stack_dependents_above_count(0, &prs), 1);
    }

    #[test]
    fn next_open_member_above_picks_the_lowest_higher_position_in_same_stack() {
        let mut closed = pr_with_stack(2, 100, 2);
        closed.state = PrState::Closed;
        let prs = vec![
            pr_with_stack(1, 100, 1),
            closed,
            pr_with_stack(4, 100, 4),
            pr_with_stack(3, 100, 3),
            pr_with_stack(9, 200, 2),
        ];

        assert_eq!(stack_next_open_member_above(0, &prs), Some(3));
        assert_eq!(stack_next_open_member_above(3, &prs), Some(2));
        assert_eq!(stack_next_open_member_above(2, &prs), None);
    }

    #[test]
    fn open_members_above_returns_higher_official_members_in_position_order() {
        let mut closed = pr_with_stack(2, 100, 2);
        closed.state = PrState::Closed;
        let mut other_repo = pr_with_stack(5, 100, 3);
        other_repo.repo = "other".to_string();
        let prs = vec![
            pr_with_stack(1, 100, 1),
            pr_with_stack(4, 100, 4),
            closed,
            pr_with_stack(3, 100, 3),
            other_repo,
            pr_with_stack(9, 200, 2),
        ];

        assert_eq!(stack_open_members_above(0, &prs), vec![3, 1]);
        assert_eq!(stack_open_members_above(3, &prs), vec![1]);
        assert_eq!(stack_open_members_above(1, &prs), Vec::<usize>::new());
    }

    #[test]
    fn collapse_official_stack_targets_keeps_highest_member_per_stack() {
        let mut other_repo = pr_with_stack(5, 100, 2);
        other_repo.repo = "other".to_string();
        let mut legacy_parent = PullRequest::for_test("owner", "repo", 20);
        legacy_parent.head_ref_name = "legacy-a".to_string();
        let mut legacy_child = PullRequest::for_test("owner", "repo", 21);
        legacy_child.base_ref_name = "legacy-a".to_string();
        let prs = vec![
            pr_with_stack(1, 100, 1),
            pr_with_stack(2, 100, 2),
            pr_with_stack(3, 100, 3),
            PullRequest::for_test("owner", "repo", 10),
            other_repo,
            legacy_parent,
            legacy_child,
        ];

        assert_eq!(collapse_official_stack_targets(&[0, 1], &prs), vec![1]);
        assert_eq!(collapse_official_stack_targets(&[2, 0, 1], &prs), vec![2]);
        assert_eq!(
            collapse_official_stack_targets(&[0, 3, 2, 4, 5, 6, 3], &prs),
            vec![2, 3, 4, 5, 6]
        );
    }
}

#[cfg(test)]
mod preserve_details_tests {
    use super::*;

    #[test]
    fn preserve_details_keeps_reactions_the_list_query_does_not_fetch() {
        let mut cached = PullRequest::for_test("o", "r", 1);
        cached.reactions.insert("heart".to_string(), 2);
        for (hydrated, updated_at) in [(false, ""), (true, ""), (false, "later")] {
            let mut refreshed = PullRequest::for_test("o", "r", 1);
            refreshed.details_hydrated = hydrated;
            refreshed.updated_at = updated_at.to_string();
            refreshed.preserve_details_from(&cached);
            assert_eq!(
                refreshed.reactions.get("heart").copied(),
                Some(2),
                "hydrated={hydrated} updated_at={updated_at:?}"
            );
        }
    }
}

#[cfg(test)]
mod pending_checks_tests {
    use super::*;

    fn check_run(
        name: &str,
        state: ChecksState,
        status: &str,
        started_at: Option<&str>,
    ) -> CheckRun {
        CheckRun {
            name: name.to_string(),
            state,
            status: status.to_string(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: started_at.map(str::to_string),
            completed_at: None,
            output_summary: String::new(),
        }
    }

    #[test]
    fn check_run_is_running_distinguishes_in_progress_from_queued_waiting_and_pending() {
        assert!(
            check_run(
                "build",
                ChecksState::Pending,
                "IN_PROGRESS",
                Some("2026-07-21T10:00:00Z")
            )
            .is_running()
        );
        assert!(check_run("build", ChecksState::Pending, "IN_PROGRESS", None).is_running());

        for status in ["QUEUED", "WAITING", "PENDING", "REQUESTED", "EXPECTED"] {
            assert!(
                !check_run(
                    "gate",
                    ChecksState::Pending,
                    status,
                    Some("2026-07-21T10:00:00Z")
                )
                .is_running(),
                "status={status} should not be considered running even with started_at"
            );
        }

        // Legacy fallback when status is empty (e.g. old cache or test fixture)
        assert!(
            check_run(
                "legacy-running",
                ChecksState::Pending,
                "",
                Some("2026-07-21T10:00:00Z")
            )
            .is_running()
        );
        assert!(!check_run("legacy-pending", ChecksState::Pending, "", None).is_running());
        assert!(
            !check_run(
                "passed",
                ChecksState::Success,
                "IN_PROGRESS",
                Some("2026-07-21T10:00:00Z")
            )
            .is_running()
        );
    }

    #[test]
    fn has_only_pending_checks_is_true_only_when_pending_checks_have_none_running() {
        let mut pr = PullRequest::for_test("o", "r", 1);
        pr.checks_state = ChecksState::Pending;

        // Without hydrated check_runs, do not assume idle/pending-only.
        assert!(!pr.has_only_pending_checks());

        // Passing + waiting/pending => only pending remain.
        pr.check_runs = vec![
            check_run("test", ChecksState::Success, "COMPLETED", None),
            check_run("deploy", ChecksState::Pending, "WAITING", None),
        ];
        assert!(pr.has_only_pending_checks());

        // Adding an IN_PROGRESS check => actively running, not pending-only.
        pr.check_runs.push(check_run(
            "lint",
            ChecksState::Pending,
            "IN_PROGRESS",
            Some("2026-07-21T10:00:00Z"),
        ));
        assert!(!pr.has_only_pending_checks());

        // Failed overall state is never pending-only.
        pr.checks_state = ChecksState::Failure;
        pr.check_runs.pop();
        assert!(!pr.has_only_pending_checks());
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        fn status_strategy() -> impl Strategy<Value = String> {
            prop_oneof![
                Just(String::new()),
                Just("WAITING".to_string()),
                Just("IN_PROGRESS".to_string()),
                Just("QUEUED".to_string()),
                Just("COMPLETED".to_string()),
            ]
        }

        fn conclusion_strategy() -> impl Strategy<Value = String> {
            prop_oneof![
                Just(String::new()),
                Just("FAILURE".to_string()),
                Just("CANCELLED".to_string()),
                Just("SUCCESS".to_string()),
                Just("NEUTRAL".to_string()),
                Just("SKIPPED".to_string()),
            ]
        }

        fn check_run_for_state(state: ChecksState) -> impl Strategy<Value = CheckRun> {
            (
                status_strategy(),
                conclusion_strategy(),
                any::<bool>(),
                any::<bool>(),
            )
                .prop_map(move |(status, conclusion, has_started, has_completed)| {
                    CheckRun {
                        name: "ci".to_string(),
                        state,
                        status,
                        details_url: String::new(),
                        conclusion,
                        started_at: has_started.then(|| "2026-01-01T00:00:00Z".to_string()),
                        completed_at: has_completed.then(|| "2026-01-01T00:05:00Z".to_string()),
                        output_summary: String::new(),
                    }
                })
        }

        proptest! {
            #[test]
            fn check_run_sort_priority_respects_state_hierarchy(
                failure in check_run_for_state(ChecksState::Failure),
                pending in check_run_for_state(ChecksState::Pending),
                unknown in check_run_for_state(ChecksState::Unknown),
                success in check_run_for_state(ChecksState::Success),
            ) {
                let pf = failure.sort_priority();
                let pp = pending.sort_priority();
                let pu = unknown.sort_priority();
                let ps = success.sort_priority();

                prop_assert!(pf <= 7 && pp <= 7 && pu <= 7 && ps <= 7);
                prop_assert!(pf < pp);
                prop_assert!(pp < pu);
                prop_assert!(pu < ps);
            }
        }
    }
}
