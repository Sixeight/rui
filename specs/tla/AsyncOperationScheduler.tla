-------------------- MODULE AsyncOperationScheduler --------------------
(*
 * Formal model of rui's asynchronous operation & background task scheduler.
 *
 * Mirrors:
 *   - crates/rui-tui/src/app/mod.rs (PendingAction, ActiveOperation)
 *   - crates/rui-tui/src/app/run.rs (prepare_pending_action, bg_tasks.diff completion)
 *   - crates/rui-tui/src/app/run_actions.rs (handle_pending_action, conflicting_operation,
 *       release_deferred_diff_action, release_queued_github_mutation)
 *   - crates/rui-tui/src/app/run_actions_fetch.rs (handle_fetch_diff_action,
 *       handle_local_checkout_action, handle_fetch_pr_by_url_action)
 *   - crates/rui-tui/src/app/run_tick.rs (prefetch, local_checkout, fetch_pr_by_url,
 *       github_mutation, close_pr, merge completions)
 *   - crates/rui-tui/src/app/run_agent.rs (handle_background_agent_action, poll_background_agent)
 *   - crates/rui-tui/src/app/key_list.rs (open_review_pr)
 *   - crates/rui-tui/src/app/key_review_actions.rs (leave_review_screen)
 *
 * Note: User actions here are guarded by `pending_action.kind = None` to prove
 * that the discovered violations occur EVEN WITHOUT multi-key batching in KeyBatch.
 * Multiple background task completions in `handle_tick_event_elapsed` run sequentially
 * in a single tick without `prepare_pending_action` in between, so completions are
 * NOT guarded by `pending_action.kind = None`.
 *)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    PRs,            \* e.g. {"pr1", "pr2"}
    MaxQueueLen     \* Small bound for exhaustive finite-state verification, e.g. 1

VARIABLES
    screen,                 \* "List" or "Review"
    current_pr,             \* PR \in PRs (meaningful when screen = "Review")
    has_worktree,           \* [PRs -> BOOLEAN]
    worktree_active,        \* "None" or PR (models self.worktree_path)
    diff_loading,           \* BOOLEAN (models self.diff_loading)

    pending_action,         \* [kind |-> ..., pr |-> ...]
    active_op,              \* "None", "PostingComment", "ChangingDraftStatus", "MergingPr"
    local_checkout_op,      \* "None", "PreparingWorktree", "PreparingLaunchWorktree", "LoadingWorktreeDiff"
    local_checkout_pr,      \* "None" or PR

    bg_diff,                \* [kind |-> "None"|"Fetch"|"PostComment", pr |-> "None"|PR]
    bg_prefetch,            \* "None" or PR
    bg_local_checkout,      \* "None" or PR
    bg_agent,               \* "None" or PR
    bg_mutation,            \* "None" or "ChangingDraftStatus"|"MergingPr"
    bg_fetch_url,           \* "None" or PR

    deferred_diff,          \* [pr |-> "None"|PR, local_checkout |-> BOOLEAN]
    queued_mutations,       \* Seq of action records
    queued_agents,          \* Seq of PR
    pr_list_refresh_pending,\* BOOLEAN (models self.pr_list_refresh_pending)

    overwrote_bg_diff,      \* TRUE if an in-flight bg_diff task handle was overwritten
    clobbered_pending       \* TRUE if a non-None pending_action was overwritten before dispatch

vars == <<
    screen, current_pr, has_worktree, worktree_active, diff_loading,
    pending_action, active_op, local_checkout_op, local_checkout_pr,
    bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
    deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
    overwrote_bg_diff, clobbered_pending
>>

None == "None"
NoAction == [kind |-> None, pr |-> None]
NoDiff == [kind |-> None, pr |-> None]
NoDeferred == [pr |-> None, local_checkout |-> FALSE]

IsCurrentPr(pr) == screen = "Review" /\ current_pr = pr

LocalCheckoutLoading == local_checkout_op # None

LocalCheckoutForCurrentPrLoading ==
    /\ local_checkout_op \in {"PreparingWorktree", "LoadingWorktreeDiff"}
    /\ local_checkout_pr # None
    /\ IsCurrentPr(local_checkout_pr)

BlockingOp == local_checkout_op = "LoadingWorktreeDiff"

CompletesWithDiff(op) == op = "PostingComment"

StartsGithubMutation(kind) ==
    kind \in {"PostComment", "ToggleDraft", "MergePr"}

CanQueueGithubMutation(kind) ==
    kind \in {"ToggleDraft", "MergePr"}

UsesDiffTask(kind) ==
    kind \in {"FetchDiff", "FetchDiffAndLocalCheckout", "PostComment"}

StartsExclusiveOp(kind) ==
    StartsGithubMutation(kind)
    \/ kind \in {"FetchDiffAndLocalCheckout", "LocalCheckout", "LaunchBackgroundAgent"}

RunsDuringPreparation(kind) ==
    IF kind = "FetchDiffAndLocalCheckout" THEN TRUE
    ELSE StartsGithubMutation(kind)

\* Exact mirror of App::conflicting_operation (run_actions.rs:270-295)
ConflictingOp(kind) ==
    IF ~StartsExclusiveOp(kind) THEN None
    ELSE IF active_op # None THEN active_op
    ELSE IF local_checkout_op # None /\ (BlockingOp \/ ~RunsDuringPreparation(kind)) THEN local_checkout_op
    ELSE None

SetPending(act) ==
    /\ pending_action' = act
    /\ clobbered_pending' = (clobbered_pending \/ pending_action.kind # None)

RequestPrListRefresh ==
    IF pending_action.kind = None THEN
        /\ pending_action' = [kind |-> "RefreshPrList", pr |-> current_pr]
        /\ UNCHANGED <<pr_list_refresh_pending, clobbered_pending>>
    ELSE IF pending_action.kind # "RefreshPrList" THEN
        /\ pr_list_refresh_pending' = TRUE
        /\ UNCHANGED <<pending_action, clobbered_pending>>
    ELSE
        /\ UNCHANGED <<pending_action, pr_list_refresh_pending, clobbered_pending>>

Init ==
    /\ screen = "List"
    /\ current_pr = "pr1"
    /\ has_worktree = [pr \in PRs |-> pr = "pr1"]
    /\ worktree_active = None
    /\ diff_loading = FALSE
    /\ pending_action = NoAction
    /\ active_op = None
    /\ local_checkout_op = None
    /\ local_checkout_pr = None
    /\ bg_diff = NoDiff
    /\ bg_prefetch = None
    /\ bg_local_checkout = None
    /\ bg_agent = None
    /\ bg_mutation = None
    /\ bg_fetch_url = None
    /\ deferred_diff = NoDeferred
    /\ queued_mutations = << >>
    /\ queued_agents = << >>
    /\ pr_list_refresh_pending = FALSE
    /\ overwrote_bg_diff = FALSE
    /\ clobbered_pending = FALSE

------------------------------------------------------------------------
(* User / UI Actions (single action at a time: pending_action.kind = None) *)
------------------------------------------------------------------------

StartListPrefetch(pr) ==
    /\ screen = "List"
    /\ bg_prefetch = None
    /\ bg_prefetch' = pr
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   pending_action, active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                   overwrote_bg_diff, clobbered_pending>>

OpenReviewPr(pr) ==
    /\ ~BlockingOp
    /\ pending_action.kind = None
    /\ screen = "List"
    /\ screen' = "Review"
    /\ current_pr' = pr
    /\ diff_loading' = TRUE
    /\ worktree_active' = None
    /\ LET kind == IF has_worktree[pr] THEN "FetchDiffAndLocalCheckout" ELSE "FetchDiff"
       IN SetPending([kind |-> kind, pr |-> pr])
    /\ UNCHANGED <<has_worktree, active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff>>

SwitchReviewPr(pr) ==
    /\ ~BlockingOp
    /\ pending_action.kind = None
    /\ screen = "Review"
    /\ pr # current_pr
    /\ current_pr' = pr
    /\ diff_loading' = TRUE
    /\ worktree_active' = None
    /\ LET kind == IF has_worktree[pr] THEN "FetchDiffAndLocalCheckout" ELSE "FetchDiff"
       IN SetPending([kind |-> kind, pr |-> pr])
    /\ UNCHANGED <<screen, has_worktree, active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff>>

LeaveReviewScreen ==
    /\ ~BlockingOp
    /\ pending_action.kind = None
    /\ screen = "Review"
    /\ screen' = "List"
    /\ worktree_active' = None
    /\ UNCHANGED <<current_pr, has_worktree, diff_loading,
                   pending_action, active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                   overwrote_bg_diff, clobbered_pending>>

UserPostComment ==
    /\ ~BlockingOp
    /\ pending_action.kind = None
    /\ screen = "Review"
    /\ SetPending([kind |-> "PostComment", pr |-> current_pr])
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff>>

UserRequestMutation(kind, pr) ==
    /\ ~BlockingOp
    /\ pending_action.kind = None
    /\ kind \in {"ToggleDraft", "MergePr"}
    /\ SetPending([kind |-> kind, pr |-> pr])
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff>>

UserFetchPrByUrl(pr) ==
    /\ ~BlockingOp
    /\ pending_action.kind = None
    /\ screen = "List"
    /\ bg_fetch_url = None
    /\ SetPending([kind |-> "FetchPrByUrl", pr |-> pr])
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff>>

UserRequestBackgroundAgent(pr) ==
    /\ ~BlockingOp
    /\ pending_action.kind = None
    /\ Len(queued_agents) < MaxQueueLen
    /\ SetPending([kind |-> "LaunchBackgroundAgent", pr |-> pr])
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff>>

------------------------------------------------------------------------
(* Event Loop: prepare_pending_action & handle_pending_action *)
------------------------------------------------------------------------

ReleaseDeferredDiff ==
    /\ pending_action.kind = None
    /\ active_op = None
    /\ ~BlockingOp
    /\ bg_diff.kind = None
    /\ deferred_diff.pr # None
    /\ IF IsCurrentPr(deferred_diff.pr)
       THEN LET kind == IF deferred_diff.local_checkout THEN "FetchDiffAndLocalCheckout"
                        ELSE "FetchDiff"
            IN pending_action' = [kind |-> kind, pr |-> deferred_diff.pr]
       ELSE pending_action' = NoAction
    /\ deferred_diff' = NoDeferred
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff, clobbered_pending>>

ReleaseQueuedMutation ==
    /\ pending_action.kind = None
    /\ Len(queued_mutations) > 0
    /\ ConflictingOp(Head(queued_mutations).kind) = None
    /\ pending_action' = Head(queued_mutations)
    /\ queued_mutations' = Tail(queued_mutations)
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_agents, pr_list_refresh_pending, overwrote_bg_diff, clobbered_pending>>

ReleaseDeferredPrListRefresh ==
    /\ pending_action.kind = None
    /\ pr_list_refresh_pending
    /\ pr_list_refresh_pending' = FALSE
    /\ pending_action' = [kind |-> "RefreshPrList", pr |-> current_pr]
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, overwrote_bg_diff, clobbered_pending>>

HandlePendingAction ==
    /\ pending_action.kind # None
    /\ LET act == pending_action
           k == act.kind
           pr == act.pr
       IN
       IF k = "LaunchBackgroundAgent" THEN
           /\ pending_action' = NoAction
           /\ IF bg_local_checkout # None \/ bg_agent # None \/ active_op # None \/ LocalCheckoutLoading
                 \/ Len(queued_agents) > 0
              THEN /\ IF Len(queued_agents) < MaxQueueLen
                      THEN queued_agents' = Append(queued_agents, pr)
                      ELSE queued_agents' = queued_agents
                   /\ UNCHANGED <<local_checkout_op, bg_agent>>
              ELSE /\ local_checkout_op' = "PreparingLaunchWorktree"
                   /\ bg_agent' = pr
                   /\ UNCHANGED queued_agents
           /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                          active_op, local_checkout_pr,
                          bg_diff, bg_prefetch, bg_local_checkout, bg_mutation, bg_fetch_url,
                          deferred_diff, queued_mutations, pr_list_refresh_pending, overwrote_bg_diff, clobbered_pending>>

       ELSE IF ConflictingOp(k) # None THEN
           /\ pending_action' = NoAction
           /\ IF k \in {"FetchDiff", "FetchDiffAndLocalCheckout"} THEN
                  /\ deferred_diff' = [pr |-> pr, local_checkout |-> (k = "FetchDiffAndLocalCheckout")]
                  /\ UNCHANGED queued_mutations
              ELSE IF CanQueueGithubMutation(k) /\ Len(queued_mutations) < MaxQueueLen THEN
                  /\ queued_mutations' = Append(queued_mutations, act)
                  /\ UNCHANGED deferred_diff
              ELSE
                  /\ UNCHANGED <<deferred_diff, queued_mutations>>
           /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                          active_op, local_checkout_op, local_checkout_pr,
                          bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                          queued_agents, pr_list_refresh_pending, overwrote_bg_diff, clobbered_pending>>

       ELSE IF UsesDiffTask(k) /\ bg_diff.kind # None THEN
           /\ pending_action' = NoAction
           /\ IF k \in {"FetchDiff", "FetchDiffAndLocalCheckout"} /\ bg_diff.pr # pr THEN
                  deferred_diff' = [pr |-> pr, local_checkout |-> (k = "FetchDiffAndLocalCheckout")]
              ELSE UNCHANGED deferred_diff
           /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                          active_op, local_checkout_op, local_checkout_pr,
                          bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                          queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff, clobbered_pending>>

       ELSE
           /\ pending_action' = NoAction
           /\ CASE k \in {"FetchDiff", "FetchDiffAndLocalCheckout"} ->
                   /\ bg_prefetch' = pr
                   /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                                  active_op, local_checkout_op, local_checkout_pr,
                                  bg_diff, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                                  deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                                  overwrote_bg_diff, clobbered_pending>>
                [] k = "PostComment" ->
                   /\ IF screen = "Review" THEN
                          /\ active_op' = "PostingComment"
                          /\ bg_diff' = [kind |-> "PostComment", pr |-> current_pr]
                          /\ bg_prefetch' = IF bg_prefetch = current_pr THEN None ELSE bg_prefetch
                      ELSE
                          /\ UNCHANGED <<active_op, bg_diff, bg_prefetch>>
                   /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                                  local_checkout_op, local_checkout_pr,
                                  bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                                  deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                                  overwrote_bg_diff, clobbered_pending>>
                [] k \in {"ToggleDraft", "MergePr"} ->
                   /\ LET op == IF k = "ToggleDraft" THEN "ChangingDraftStatus" ELSE "MergingPr"
                      IN /\ active_op' = op
                         /\ bg_mutation' = op
                   /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                                  local_checkout_op, local_checkout_pr,
                                  bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_fetch_url,
                                  deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                                  overwrote_bg_diff, clobbered_pending>>
                [] k = "LocalCheckout" ->
                   /\ IF bg_local_checkout = None /\ screen = "Review" THEN
                          /\ local_checkout_pr' = current_pr
                          /\ local_checkout_op' = IF has_worktree[current_pr]
                                                  THEN "LoadingWorktreeDiff"
                                                  ELSE "PreparingWorktree"
                          /\ bg_local_checkout' = current_pr
                      ELSE
                          /\ UNCHANGED <<local_checkout_pr, local_checkout_op, bg_local_checkout>>
                   /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                                  active_op, bg_diff, bg_prefetch, bg_agent, bg_mutation, bg_fetch_url,
                                  deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                                  overwrote_bg_diff, clobbered_pending>>
                [] k = "FetchPrByUrl" ->
                   /\ diff_loading' = TRUE
                   /\ bg_fetch_url' = pr
                   /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active,
                                  active_op, local_checkout_op, local_checkout_pr,
                                  bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation,
                                  deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                                  overwrote_bg_diff, clobbered_pending>>
                [] k = "RefreshPrList" ->
                   /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                                  active_op, local_checkout_op, local_checkout_pr,
                                  bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                                  deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                                  overwrote_bg_diff, clobbered_pending>>

------------------------------------------------------------------------
(* Background Task Completions (faithful to run.rs:907 -> tokio::select! / Event::Tick) *)
------------------------------------------------------------------------

CompletePrefetch(ok) ==
    /\ pending_action.kind = None
    /\ bg_prefetch # None
    /\ LET pr == bg_prefetch IN
       /\ bg_prefetch' = None
       /\ IF bg_diff.kind = None /\ IsCurrentPr(pr) /\ diff_loading THEN
              /\ bg_diff' = [kind |-> "Fetch", pr |-> pr]
              /\ overwrote_bg_diff' = (overwrote_bg_diff \/ bg_diff.kind # None)
          ELSE
              /\ UNCHANGED <<bg_diff, overwrote_bg_diff>>
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   pending_action, active_op, local_checkout_op, local_checkout_pr,
                   bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending, clobbered_pending>>

CompleteDiff(ok) ==
    /\ pending_action.kind = None
    /\ bg_diff.kind # None
    /\ LET task == bg_diff
           is_cur == IsCurrentPr(task.pr)
           completed_gh == CompletesWithDiff(active_op)
       IN
       /\ bg_diff' = NoDiff
       /\ diff_loading' = IF is_cur THEN LocalCheckoutForCurrentPrLoading ELSE diff_loading
       /\ IF completed_gh THEN
              /\ RequestPrListRefresh
              /\ active_op' = None
          ELSE IF screen = "Review"
                  /\ has_worktree[current_pr]
                  /\ worktree_active = None
                  /\ ~LocalCheckoutLoading
                  /\ ok
          THEN
              /\ SetPending([kind |-> "LocalCheckout", pr |-> current_pr])
              /\ UNCHANGED <<active_op, pr_list_refresh_pending>>
          ELSE
              /\ UNCHANGED <<pending_action, pr_list_refresh_pending, clobbered_pending, active_op>>
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active,
                   local_checkout_op, local_checkout_pr,
                   bg_prefetch, bg_local_checkout, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, overwrote_bg_diff>>

CompleteLocalCheckout(ok) ==
    /\ pending_action.kind = None
    /\ bg_local_checkout # None
    /\ LET pr == bg_local_checkout
           target_changed == (local_checkout_pr # None /\ ~IsCurrentPr(local_checkout_pr))
       IN
       /\ bg_local_checkout' = None
       /\ local_checkout_op' = None
       /\ local_checkout_pr' = None
       /\ IF ok /\ ~target_changed THEN
              /\ worktree_active' = pr
              /\ diff_loading' = FALSE
              /\ UNCHANGED <<pending_action, queued_mutations, clobbered_pending>>
          ELSE IF ok /\ target_changed THEN
              /\ UNCHANGED <<worktree_active, diff_loading>>
              /\ IF pending_action.kind = None /\ ~diff_loading /\ worktree_active = None
                    /\ screen = "Review" /\ has_worktree[current_pr]
                 THEN IF active_op # None
                      THEN /\ IF Len(queued_mutations) < MaxQueueLen
                              THEN queued_mutations' = Append(queued_mutations,
                                     [kind |-> "LocalCheckout", pr |-> current_pr])
                              ELSE UNCHANGED queued_mutations
                           /\ UNCHANGED <<pending_action, clobbered_pending>>
                      ELSE /\ SetPending([kind |-> "LocalCheckout", pr |-> current_pr])
                           /\ UNCHANGED queued_mutations
                 ELSE UNCHANGED <<pending_action, queued_mutations, clobbered_pending>>
          ELSE
              /\ IF ~target_changed /\ bg_diff.kind = None /\ bg_prefetch = None /\ bg_fetch_url = None
                 THEN diff_loading' = FALSE
                 ELSE UNCHANGED diff_loading
              /\ UNCHANGED <<worktree_active, pending_action, queued_mutations, clobbered_pending>>
    /\ UNCHANGED <<screen, current_pr, has_worktree, active_op,
                   bg_diff, bg_prefetch, bg_agent, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_agents, pr_list_refresh_pending, overwrote_bg_diff>>

CompleteFetchPrByUrl(ok) ==
    /\ pending_action.kind = None
    /\ bg_fetch_url # None
    /\ LET pr == bg_fetch_url IN
       /\ bg_fetch_url' = None
       /\ IF ok THEN
              /\ screen' = "Review"
              /\ current_pr' = pr
              /\ worktree_active' = None
              /\ SetPending([kind |-> "FetchDiff", pr |-> pr])
              /\ UNCHANGED diff_loading
          ELSE
              /\ diff_loading' = FALSE
              /\ UNCHANGED <<screen, current_pr, worktree_active, pending_action, clobbered_pending>>
    /\ UNCHANGED <<has_worktree, active_op, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_mutation,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending, overwrote_bg_diff>>

CompleteMutation(ok) ==
    /\ pending_action.kind = None
    /\ bg_mutation # None
    /\ LET op == bg_mutation IN
       /\ bg_mutation' = None
       /\ active_op' = None
       /\ IF ok /\ op = "MergingPr" THEN
              RequestPrListRefresh
          ELSE
              UNCHANGED <<pending_action, pr_list_refresh_pending, clobbered_pending>>
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, overwrote_bg_diff>>

\* Same-tick sequential completion in handle_tick_event_elapsed:
\* fetch_pr_by_url succeeds (setting pending_action = FetchDiff)
\* AND bg_tasks.merge succeeds in the same tick -> schedule_or_defer_pr_list_refresh defers RefreshPrList!
SameTickFetchUrlAndMergeComplete ==
    /\ pending_action.kind = None
    /\ bg_fetch_url # None
    /\ bg_mutation = "MergingPr"
    /\ LET pr == bg_fetch_url IN
       /\ bg_fetch_url' = None
       /\ bg_mutation' = None
       /\ active_op' = None
       /\ screen' = "Review"
       /\ current_pr' = pr
       /\ worktree_active' = None
       /\ pending_action' = [kind |-> "FetchDiff", pr |-> pr]
       /\ pr_list_refresh_pending' = TRUE
    /\ UNCHANGED <<has_worktree, diff_loading, local_checkout_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_agent,
                   deferred_diff, queued_mutations, queued_agents, overwrote_bg_diff, clobbered_pending>>

CompleteBackgroundAgentFinish ==
    /\ pending_action.kind = None
    /\ bg_agent # None
    /\ bg_agent' = None
    /\ local_checkout_op' = None
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   pending_action, active_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, queued_agents, pr_list_refresh_pending,
                   overwrote_bg_diff, clobbered_pending>>

DequeueBackgroundAgent ==
    /\ pending_action.kind = None
    /\ bg_agent = None
    /\ bg_local_checkout = None
    /\ active_op = None
    /\ ~LocalCheckoutLoading
    /\ Len(queued_agents) > 0
    /\ local_checkout_op' = "PreparingLaunchWorktree"
    /\ bg_agent' = Head(queued_agents)
    /\ queued_agents' = Tail(queued_agents)
    /\ UNCHANGED <<screen, current_pr, has_worktree, worktree_active, diff_loading,
                   pending_action, active_op, local_checkout_pr,
                   bg_diff, bg_prefetch, bg_local_checkout, bg_mutation, bg_fetch_url,
                   deferred_diff, queued_mutations, pr_list_refresh_pending, overwrote_bg_diff, clobbered_pending>>

Next ==
    \/ \E pr \in PRs : StartListPrefetch(pr)
    \/ \E pr \in PRs : OpenReviewPr(pr)
    \/ \E pr \in PRs : SwitchReviewPr(pr)
    \/ LeaveReviewScreen
    \/ UserPostComment
    \/ \E k \in {"ToggleDraft", "MergePr"}, pr \in PRs : UserRequestMutation(k, pr)
    \/ \E pr \in PRs : UserFetchPrByUrl(pr)
    \/ \E pr \in PRs : UserRequestBackgroundAgent(pr)
    \/ ReleaseDeferredDiff
    \/ ReleaseQueuedMutation
    \/ ReleaseDeferredPrListRefresh
    \/ HandlePendingAction
    \/ \E ok \in BOOLEAN : CompletePrefetch(ok)
    \/ \E ok \in BOOLEAN : CompleteDiff(ok)
    \/ \E ok \in BOOLEAN : CompleteLocalCheckout(ok)
    \/ \E ok \in BOOLEAN : CompleteFetchPrByUrl(ok)
    \/ \E ok \in BOOLEAN : CompleteMutation(ok)
    \/ SameTickFetchUrlAndMergeComplete
    \/ CompleteBackgroundAgentFinish
    \/ DequeueBackgroundAgent

Spec == Init /\ [][Next]_vars

------------------------------------------------------------------------
(* Safety Invariants *)
------------------------------------------------------------------------

InvNoOverwrittenBgDiff == ~overwrote_bg_diff

InvNoClobberedPendingAction == ~clobbered_pending

InvDiffLoadingHasDriver ==
    (screen = "Review" /\ diff_loading) =>
        \/ (pending_action.kind \in {"FetchDiff", "FetchDiffAndLocalCheckout", "LocalCheckout"})
        \/ (bg_diff.kind # None /\ bg_diff.pr = current_pr)
        \/ (bg_prefetch = current_pr)
        \/ (deferred_diff.pr = current_pr)
        \/ (bg_local_checkout = current_pr)
        \/ (bg_fetch_url # None)

InvLocalCheckoutOpMatchesTask ==
    (local_checkout_op # None) <=> (bg_local_checkout # None \/ bg_agent # None)

InvActiveOpMatchesTask ==
    (active_op # None) <=>
        (bg_mutation # None \/ (bg_diff.kind = "PostComment"))

InvWorktreeMutex == ~(bg_local_checkout # None /\ bg_agent # None)

========================================================================
