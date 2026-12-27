use super::{ChecksState, PrState, PullRequest, ReviewerState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestReadiness {
    checks: ChecksFact,
    review: ReviewFact,
    merge: MergeFact,
    conversations: ConversationFact,
    draft: bool,
    auto_merge: bool,
    viewer_is_author: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChecksFact {
    Passed,
    Failed,
    Pending,
    Loading,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReviewFact {
    Approved,
    ChangesRequested { people: u64 },
    NeedsCodeOwner,
    Count { approved: u64, required: u64 },
    Required,
    Pending { people: u64 },
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MergeFact {
    Clean,
    Conflicts,
    Behind,
    Blocked,
    Unstable,
    HasHooks,
    Draft,
    Unknown,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConversationFact {
    Clear,
    Unresolved(u64),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadinessTone {
    Ready,
    Info,
    Warning,
    Danger,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadinessItemKind {
    Ready,
    AutoMerge,
    Merged,
    Closed,
    ChecksPassed,
    ChecksFailed,
    ChecksPending,
    ChecksLoading,
    ChecksMissing,
    ReviewApproved,
    ChangesRequested,
    ReviewNeeded,
    Unresolved(u64),
    ConversationsLoading,
    Draft,
    Conflicts,
    Behind,
    Unstable,
    Hooks,
    Blocked,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadinessItem {
    pub kind: ReadinessItemKind,
    pub label: String,
    pub tone: ReadinessTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadinessSummary {
    pub items: Vec<ReadinessItem>,
    pub next_action: Option<&'static str>,
}

impl PullRequestReadiness {
    pub fn from_pull_request(pr: &PullRequest) -> Self {
        let status = pr.merge_state_status.as_deref();
        let draft = pr.draft || status == Some("DRAFT");
        let merge = if pr.state == PrState::Closed {
            MergeFact::Closed
        } else if pr.state == PrState::Merged {
            MergeFact::Merged
        } else if pr.conflicting || status == Some("DIRTY") {
            MergeFact::Conflicts
        } else {
            match status {
                Some("CLEAN") => MergeFact::Clean,
                Some("BEHIND") => MergeFact::Behind,
                Some("BLOCKED") => MergeFact::Blocked,
                Some("UNSTABLE") => MergeFact::Unstable,
                Some("HAS_HOOKS") => MergeFact::HasHooks,
                Some("DRAFT") => MergeFact::Draft,
                _ => MergeFact::Unknown,
            }
        };

        let checks = if !pr.status_hydrated {
            ChecksFact::Loading
        } else {
            match pr.checks_state {
                ChecksState::Success => ChecksFact::Passed,
                ChecksState::Failure => ChecksFact::Failed,
                ChecksState::Pending => ChecksFact::Pending,
                ChecksState::Unknown => ChecksFact::Missing,
            }
        };

        let conversations = if !pr.unresolved_threads_hydrated {
            ConversationFact::Unknown
        } else if pr.unresolved_review_thread_count > 0 {
            ConversationFact::Unresolved(pr.unresolved_review_thread_count)
        } else {
            ConversationFact::Clear
        };

        Self {
            checks,
            review: review_fact(pr),
            merge,
            conversations,
            draft,
            auto_merge: pr.auto_merge_enabled,
            viewer_is_author: pr.is_author,
        }
    }

    pub fn overview_summary(&self) -> ReadinessSummary {
        if self.merge == MergeFact::Closed {
            return ReadinessSummary {
                items: vec![ReadinessItem {
                    kind: ReadinessItemKind::Closed,
                    label: "closed".to_string(),
                    tone: ReadinessTone::Danger,
                }],
                next_action: None,
            };
        }
        if self.merge == MergeFact::Merged {
            return ReadinessSummary {
                items: vec![ReadinessItem {
                    kind: ReadinessItemKind::Merged,
                    label: "merged".to_string(),
                    tone: ReadinessTone::Info,
                }],
                next_action: None,
            };
        }
        if self.is_ready() {
            return if self.auto_merge {
                ReadinessSummary {
                    items: vec![ReadinessItem {
                        kind: ReadinessItemKind::AutoMerge,
                        label: "auto-merge on".to_string(),
                        tone: ReadinessTone::Info,
                    }],
                    next_action: None,
                }
            } else {
                ReadinessSummary {
                    items: vec![ReadinessItem {
                        kind: ReadinessItemKind::Ready,
                        label: "ready to merge".to_string(),
                        tone: ReadinessTone::Ready,
                    }],
                    next_action: None,
                }
            };
        }

        let mut items = Vec::new();
        match self.checks {
            ChecksFact::Failed => items.push(ReadinessItem {
                kind: ReadinessItemKind::ChecksFailed,
                label: "checks failing".to_string(),
                tone: ReadinessTone::Danger,
            }),
            ChecksFact::Pending => items.push(ReadinessItem {
                kind: ReadinessItemKind::ChecksPending,
                label: "checks pending".to_string(),
                tone: ReadinessTone::Warning,
            }),
            ChecksFact::Loading => items.push(ReadinessItem {
                kind: ReadinessItemKind::ChecksLoading,
                label: "checks loading".to_string(),
                tone: ReadinessTone::Muted,
            }),
            ChecksFact::Missing => items.push(ReadinessItem {
                kind: ReadinessItemKind::ChecksMissing,
                label: "checks missing".to_string(),
                tone: ReadinessTone::Muted,
            }),
            ChecksFact::Passed => {}
        }
        match self.review {
            ReviewFact::ChangesRequested { people } if people > 0 => items.push(ReadinessItem {
                kind: ReadinessItemKind::ChangesRequested,
                label: format!("changes requested {people}"),
                tone: ReadinessTone::Danger,
            }),
            ReviewFact::ChangesRequested { .. } => items.push(ReadinessItem {
                kind: ReadinessItemKind::ChangesRequested,
                label: "changes requested".to_string(),
                tone: ReadinessTone::Danger,
            }),
            ReviewFact::NeedsCodeOwner => items.push(ReadinessItem {
                kind: ReadinessItemKind::ReviewNeeded,
                label: "needs code owner".to_string(),
                tone: ReadinessTone::Warning,
            }),
            ReviewFact::Count { approved, required } => items.push(ReadinessItem {
                kind: ReadinessItemKind::ReviewNeeded,
                label: format!("review {approved}/{required}"),
                tone: ReadinessTone::Warning,
            }),
            ReviewFact::Required => items.push(ReadinessItem {
                kind: ReadinessItemKind::ReviewNeeded,
                label: "review required".to_string(),
                tone: ReadinessTone::Warning,
            }),
            ReviewFact::Pending { people } => items.push(ReadinessItem {
                kind: ReadinessItemKind::ReviewNeeded,
                label: format!("review pending {people}"),
                tone: ReadinessTone::Warning,
            }),
            ReviewFact::Approved | ReviewFact::None => {}
        }
        match self.conversations {
            ConversationFact::Unresolved(count) => items.push(ReadinessItem {
                kind: ReadinessItemKind::Unresolved(count),
                label: format!("{count} unresolved"),
                tone: ReadinessTone::Warning,
            }),
            ConversationFact::Unknown => items.push(ReadinessItem {
                kind: ReadinessItemKind::ConversationsLoading,
                label: "conversations loading".to_string(),
                tone: ReadinessTone::Muted,
            }),
            ConversationFact::Clear => {}
        }
        if self.draft {
            items.push(ReadinessItem {
                kind: ReadinessItemKind::Draft,
                label: "draft".to_string(),
                tone: ReadinessTone::Muted,
            });
        }
        match self.merge {
            MergeFact::Conflicts => items.push(ReadinessItem {
                kind: ReadinessItemKind::Conflicts,
                label: "conflicts".to_string(),
                tone: ReadinessTone::Danger,
            }),
            MergeFact::Behind => items.push(ReadinessItem {
                kind: ReadinessItemKind::Behind,
                label: "behind".to_string(),
                tone: ReadinessTone::Warning,
            }),
            MergeFact::Unstable => items.push(ReadinessItem {
                kind: ReadinessItemKind::Unstable,
                label: "unstable".to_string(),
                tone: ReadinessTone::Warning,
            }),
            MergeFact::HasHooks => items.push(ReadinessItem {
                kind: ReadinessItemKind::Hooks,
                label: "waiting on hooks".to_string(),
                tone: ReadinessTone::Warning,
            }),
            MergeFact::Unknown => items.push(ReadinessItem {
                kind: ReadinessItemKind::Unknown,
                label: "merge status unknown".to_string(),
                tone: ReadinessTone::Muted,
            }),
            MergeFact::Blocked if !self.has_explanatory_blocker() => items.push(ReadinessItem {
                kind: ReadinessItemKind::Blocked,
                label: "blocked".to_string(),
                tone: ReadinessTone::Danger,
            }),
            MergeFact::Blocked
            | MergeFact::Clean
            | MergeFact::Draft
            | MergeFact::Closed
            | MergeFact::Merged => {}
        }
        if self.auto_merge {
            items.push(ReadinessItem {
                kind: ReadinessItemKind::AutoMerge,
                label: "auto-merge on".to_string(),
                tone: ReadinessTone::Info,
            });
        }
        let next_action = self.next_action();
        if items.is_empty() && next_action.is_none() {
            items.push(ReadinessItem {
                kind: ReadinessItemKind::Unknown,
                label: "merge status unknown".to_string(),
                tone: ReadinessTone::Muted,
            });
        }
        ReadinessSummary { items, next_action }
    }

    pub fn overview_line(&self) -> String {
        let summary = self.overview_summary();
        let mut parts: Vec<String> = summary.items.into_iter().map(|item| item.label).collect();
        if let Some(action) = summary.next_action {
            parts.push(action.to_string());
        }
        parts.join(" · ")
    }

    fn is_ready(&self) -> bool {
        self.checks == ChecksFact::Passed
            && matches!(self.review, ReviewFact::Approved | ReviewFact::None)
            && self.conversations == ConversationFact::Clear
            && !self.draft
            && self.merge == MergeFact::Clean
    }

    fn has_explanatory_blocker(&self) -> bool {
        matches!(self.checks, ChecksFact::Failed | ChecksFact::Pending)
            || !matches!(self.review, ReviewFact::Approved | ReviewFact::None)
            || matches!(self.conversations, ConversationFact::Unresolved(_))
            || self.draft
            || matches!(
                self.merge,
                MergeFact::Conflicts
                    | MergeFact::Behind
                    | MergeFact::Unstable
                    | MergeFact::HasHooks
            )
    }

    fn next_action(&self) -> Option<&'static str> {
        if self.merge == MergeFact::Conflicts {
            return Some("resolve conflicts");
        }
        if self.checks == ChecksFact::Failed {
            return Some("fix checks");
        }
        if self.merge == MergeFact::Behind {
            return Some("update branch");
        }
        if matches!(self.review, ReviewFact::ChangesRequested { .. }) {
            return Some("address feedback");
        }
        if matches!(self.conversations, ConversationFact::Unresolved(_)) {
            return Some("resolve conversations");
        }
        if matches!(
            self.review,
            ReviewFact::NeedsCodeOwner
                | ReviewFact::Count { .. }
                | ReviewFact::Required
                | ReviewFact::Pending { .. }
        ) {
            return Some("waiting on review");
        }
        if self.draft && self.viewer_is_author {
            return Some("mark ready");
        }
        if self.checks == ChecksFact::Pending {
            return Some("waiting on checks");
        }
        None
    }
}

fn review_fact(pr: &PullRequest) -> ReviewFact {
    let changes_requested = human_count(pr, ReviewerState::ChangesRequested);
    let pending = human_count(pr, ReviewerState::Pending);
    let approved = pr.approved_review_count();
    let required = pr.required_approving_review_count;
    match pr.review_decision.as_deref() {
        Some("APPROVED") => ReviewFact::Approved,
        Some("CHANGES_REQUESTED") => ReviewFact::ChangesRequested {
            people: changes_requested,
        },
        Some("REVIEW_REQUIRED") if pr.requires_code_owner_reviews && approved >= required => {
            ReviewFact::NeedsCodeOwner
        }
        Some("REVIEW_REQUIRED") if required > 0 => ReviewFact::Count { approved, required },
        Some("REVIEW_REQUIRED") => ReviewFact::Required,
        _ if changes_requested > 0 => ReviewFact::ChangesRequested {
            people: changes_requested,
        },
        _ if approved > 0 && approved >= required => ReviewFact::Approved,
        _ if required > 0 => ReviewFact::Count { approved, required },
        _ if pending > 0 => ReviewFact::Pending { people: pending },
        _ => ReviewFact::None,
    }
}

fn human_count(pr: &PullRequest, state: ReviewerState) -> u64 {
    pr.reviewers
        .iter()
        .filter(|reviewer| !reviewer.is_bot && reviewer.state == state)
        .count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_pr() -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", 7);
        pr.status_hydrated = true;
        pr.checks_state = ChecksState::Success;
        pr.unresolved_threads_hydrated = true;
        pr.merge_state_status = Some("CLEAN".to_string());
        pr.review_decision = Some("APPROVED".to_string());
        pr.is_author = true;
        pr
    }

    fn line(pr: &PullRequest) -> String {
        PullRequestReadiness::from_pull_request(pr).overview_line()
    }

    #[test]
    fn hydrated_clean_approved_pr_is_ready_to_merge() {
        assert_eq!(line(&ready_pr()), "ready to merge");
    }

    #[test]
    fn auto_merge_replaces_the_ready_line() {
        let mut pr = ready_pr();
        pr.auto_merge_enabled = true;
        assert_eq!(line(&pr), "auto-merge on");
    }

    #[test]
    fn failed_checks_say_fix_checks() {
        let mut pr = ready_pr();
        pr.checks_state = ChecksState::Failure;
        assert_eq!(line(&pr), "checks failing · fix checks");
    }

    #[test]
    fn unhydrated_checks_stay_loading_and_are_not_ready() {
        let mut pr = ready_pr();
        pr.status_hydrated = false;
        pr.checks_state = ChecksState::Success;
        assert_eq!(line(&pr), "checks loading");
    }

    #[test]
    fn hydrated_missing_rollup_says_checks_missing() {
        let mut pr = ready_pr();
        pr.checks_state = ChecksState::Unknown;
        assert_eq!(line(&pr), "checks missing");
    }

    #[test]
    fn unknown_merge_state_is_not_treated_as_clean() {
        let mut pr = ready_pr();
        pr.merge_state_status = Some("UNKNOWN".to_string());
        assert_eq!(line(&pr), "merge status unknown");

        pr.merge_state_status = None;
        assert_eq!(line(&pr), "merge status unknown");
    }

    #[test]
    fn conflicting_flag_says_resolve_conflicts_when_merge_state_is_unknown() {
        let mut pr = ready_pr();
        pr.merge_state_status = Some("UNKNOWN".to_string());
        pr.conflicting = true;
        assert_eq!(line(&pr), "conflicts · resolve conflicts");
    }

    #[test]
    fn dirty_merge_state_says_resolve_conflicts() {
        let mut pr = ready_pr();
        pr.merge_state_status = Some("DIRTY".to_string());
        assert_eq!(line(&pr), "conflicts · resolve conflicts");
    }

    #[test]
    fn behind_says_update_branch() {
        let mut pr = ready_pr();
        pr.merge_state_status = Some("BEHIND".to_string());
        assert_eq!(line(&pr), "behind · update branch");
    }

    #[test]
    fn unresolved_threads_say_resolve_conversations() {
        let mut pr = ready_pr();
        pr.unresolved_review_thread_count = 2;
        assert_eq!(line(&pr), "2 unresolved · resolve conversations");
    }

    #[test]
    fn unhydrated_thread_count_does_not_report_zero() {
        let mut pr = ready_pr();
        pr.unresolved_threads_hydrated = false;
        pr.unresolved_review_thread_count = 4;
        assert_eq!(line(&pr), "conversations loading");
    }

    #[test]
    fn author_draft_says_mark_ready() {
        let mut pr = ready_pr();
        pr.draft = true;
        assert_eq!(line(&pr), "draft · mark ready");
    }

    #[test]
    fn draft_merge_state_counts_as_draft() {
        let mut pr = ready_pr();
        pr.merge_state_status = Some("DRAFT".to_string());
        assert_eq!(line(&pr), "draft · mark ready");
    }

    #[test]
    fn other_peoples_draft_omits_mark_ready() {
        let mut pr = ready_pr();
        pr.draft = true;
        pr.is_author = false;
        assert_eq!(line(&pr), "draft");
    }

    #[test]
    fn changes_requested_says_address_feedback() {
        let mut pr = ready_pr();
        pr.review_decision = Some("CHANGES_REQUESTED".to_string());
        pr.reviewers.push(super::super::ReviewerInfo {
            login: "bob".to_string(),
            state: ReviewerState::ChangesRequested,
            is_bot: false,
            is_team: false,
        });
        assert_eq!(line(&pr), "changes requested 1 · address feedback");
    }

    #[test]
    fn review_required_shows_the_count_and_waits() {
        let mut pr = ready_pr();
        pr.review_decision = Some("REVIEW_REQUIRED".to_string());
        pr.required_approving_review_count = 2;
        assert_eq!(line(&pr), "review 0/2 · waiting on review");
    }

    #[test]
    fn needs_code_owner_when_approvals_meet_the_count() {
        let mut pr = ready_pr();
        pr.review_decision = Some("REVIEW_REQUIRED".to_string());
        pr.required_approving_review_count = 1;
        pr.requires_code_owner_reviews = true;
        pr.reviewers.push(super::super::ReviewerInfo {
            login: "alice".to_string(),
            state: ReviewerState::Approved,
            is_bot: false,
            is_team: false,
        });
        assert_eq!(line(&pr), "needs code owner · waiting on review");
    }

    #[test]
    fn failing_checks_outrank_unresolved_and_behind() {
        let mut pr = ready_pr();
        pr.checks_state = ChecksState::Failure;
        pr.unresolved_review_thread_count = 2;
        pr.merge_state_status = Some("BEHIND".to_string());
        assert_eq!(
            line(&pr),
            "checks failing · 2 unresolved · behind · fix checks"
        );
    }

    #[test]
    fn blocked_with_a_failing_check_does_not_add_a_second_blocker_word() {
        let mut pr = ready_pr();
        pr.checks_state = ChecksState::Failure;
        pr.merge_state_status = Some("BLOCKED".to_string());
        assert_eq!(line(&pr), "checks failing · fix checks");
    }

    #[test]
    fn blocked_without_a_known_cause_stays_blocked() {
        let mut pr = ready_pr();
        pr.merge_state_status = Some("BLOCKED".to_string());
        assert_eq!(line(&pr), "blocked");
    }

    #[test]
    fn closed_and_merged_ignore_other_signals() {
        let mut pr = ready_pr();
        pr.state = PrState::Closed;
        pr.checks_state = ChecksState::Failure;
        assert_eq!(line(&pr), "closed");

        pr.state = PrState::Merged;
        assert_eq!(line(&pr), "merged");
    }

    #[test]
    fn pending_checks_wait() {
        let mut pr = ready_pr();
        pr.checks_state = ChecksState::Pending;
        assert_eq!(line(&pr), "checks pending · waiting on checks");
    }

    #[test]
    fn overview_summary_reports_semantic_tones_and_next_action() {
        let mut pr = ready_pr();
        let ready = PullRequestReadiness::from_pull_request(&pr).overview_summary();
        assert_eq!(
            ready.items,
            vec![ReadinessItem {
                kind: ReadinessItemKind::Ready,
                label: "ready to merge".to_string(),
                tone: ReadinessTone::Ready,
            }]
        );
        assert_eq!(ready.next_action, None);

        pr.checks_state = ChecksState::Failure;
        pr.unresolved_review_thread_count = 2;
        pr.merge_state_status = Some("BEHIND".to_string());
        let blocked = PullRequestReadiness::from_pull_request(&pr).overview_summary();
        assert_eq!(
            blocked.items,
            vec![
                ReadinessItem {
                    kind: ReadinessItemKind::ChecksFailed,
                    label: "checks failing".to_string(),
                    tone: ReadinessTone::Danger,
                },
                ReadinessItem {
                    kind: ReadinessItemKind::Unresolved(2),
                    label: "2 unresolved".to_string(),
                    tone: ReadinessTone::Warning,
                },
                ReadinessItem {
                    kind: ReadinessItemKind::Behind,
                    label: "behind".to_string(),
                    tone: ReadinessTone::Warning,
                },
            ]
        );
        assert_eq!(blocked.next_action, Some("fix checks"));
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        fn merge_status_strategy() -> impl Strategy<Value = Option<String>> {
            prop_oneof![
                Just(None),
                Just(Some("CLEAN".to_string())),
                Just(Some("DIRTY".to_string())),
                Just(Some("BEHIND".to_string())),
                Just(Some("BLOCKED".to_string())),
                Just(Some("UNSTABLE".to_string())),
                Just(Some("HAS_HOOKS".to_string())),
                Just(Some("DRAFT".to_string())),
                Just(Some("UNKNOWN".to_string())),
            ]
        }

        fn state_strategy() -> impl Strategy<Value = PrState> {
            prop_oneof![
                Just(PrState::Open),
                Just(PrState::Closed),
                Just(PrState::Merged),
            ]
        }

        fn checks_strategy() -> impl Strategy<Value = ChecksState> {
            prop_oneof![
                Just(ChecksState::Success),
                Just(ChecksState::Failure),
                Just(ChecksState::Pending),
                Just(ChecksState::Unknown),
            ]
        }

        proptest! {
            #[test]
            fn readiness_overview_summary_is_consistent_and_non_empty(
                state in state_strategy(),
                draft in any::<bool>(),
                conflicting in any::<bool>(),
                auto_merge in any::<bool>(),
                status_hydrated in any::<bool>(),
                checks_state in checks_strategy(),
                unresolved_hydrated in any::<bool>(),
                unresolved_count in 0u64..5,
                merge_state_status in merge_status_strategy(),
                is_author in any::<bool>(),
            ) {
                let mut pr = PullRequest::for_test("o", "r", 1);
                pr.state = state;
                pr.draft = draft;
                pr.conflicting = conflicting;
                pr.auto_merge_enabled = auto_merge;
                pr.status_hydrated = status_hydrated;
                pr.checks_state = checks_state;
                pr.unresolved_threads_hydrated = unresolved_hydrated;
                pr.unresolved_review_thread_count = unresolved_count;
                pr.merge_state_status = merge_state_status.clone();
                pr.is_author = is_author;

                let readiness = PullRequestReadiness::from_pull_request(&pr);
                let summary = readiness.overview_summary();

                // Summary must always convey at least one status item.
                prop_assert!(!summary.items.is_empty());

                match state {
                    PrState::Closed => {
                        prop_assert_eq!(summary.items.len(), 1);
                        prop_assert_eq!(summary.items[0].kind, ReadinessItemKind::Closed);
                        prop_assert_eq!(summary.next_action, None);
                    }
                    PrState::Merged => {
                        prop_assert_eq!(summary.items.len(), 1);
                        prop_assert_eq!(summary.items[0].kind, ReadinessItemKind::Merged);
                        prop_assert_eq!(summary.next_action, None);
                    }
                    PrState::Open => {
                        let has_hard_blocker = draft
                            || conflicting
                            || merge_state_status.as_deref() == Some("DRAFT")
                            || merge_state_status.as_deref() == Some("DIRTY")
                            || (status_hydrated && checks_state != ChecksState::Success)
                            || !status_hydrated
                            || !unresolved_hydrated
                            || unresolved_count > 0
                            || merge_state_status.as_deref() != Some("CLEAN");
                        if has_hard_blocker {
                            prop_assert!(!readiness.is_ready());
                            let has_ready_badge = summary
                                .items
                                .iter()
                                .any(|item| item.kind == ReadinessItemKind::Ready);
                            prop_assert!(!has_ready_badge, "blocked PR must not show Ready");
                        } else if readiness.is_ready() {
                            prop_assert_eq!(summary.items.len(), 1);
                            let expected_kind = if auto_merge {
                                ReadinessItemKind::AutoMerge
                            } else {
                                ReadinessItemKind::Ready
                            };
                            prop_assert_eq!(summary.items[0].kind, expected_kind);
                        }
                    }
                }
            }
        }
    }
}
