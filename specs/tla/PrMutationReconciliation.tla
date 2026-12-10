------------------- MODULE PrMutationReconciliation -------------------
(*
 * Formal model of rui's optimistic PR mutation & stale refresh reconciliation.
 *
 * Mirrors:
 *   - crates/rui-core/src/types/pr_mutation.rs
 *       (record_pr_mutation, apply_pr_mutations, reconcile_pr_mutations, reconcile_pr_draft_checks)
 *   - crates/rui-tui/src/app/pr_mutations.rs
 *   - crates/rui-tui/src/app/run_tick_results.rs
 *       (handle_toggle_draft_success, handle_merge_success, handle_close_pr_success,
 *        apply_pr_list_refresh_result)
 *   - crates/rui-tui/src/app/run_tick.rs (checks refresh + reconcile_pr_draft_checks)
 *)
EXTENDS Naturals, Sequences, FiniteSets, TLC

CONSTANTS
    MaxVer,                     \* Small version bound to keep state space finite, e.g. 3
    AllowNonMonotonicReplicas   \* FALSE: per-source monotonic reads; TRUE: allows replica rollback

VARIABLES
    \* Server ground truth for a single PR (#1)
    srv_state,          \* "Open", "Closed", "Merged"
    srv_draft,          \* BOOLEAN
    srv_auto_merge,     \* BOOLEAN
    srv_ver,            \* 0..MaxVer (monotonically bumps on every local or external change)

    \* History of server snapshots (models GitHub API eventual consistency / stale caches per source)
    \* Map from version -> [state, draft, auto_merge]
    srv_history,
    last_seen_ver,      \* [Sources -> 0..MaxVer] per-source high-water mark for monotonic reads

    \* Last version known to have been written by rui itself (for Read-Your-Writes invariant)
    last_local_write_ver,
    last_local_removed,
    last_local_draft,       \* "None" or BOOLEAN
    last_local_auto_merge,  \* "None" or BOOLEAN
    external_change_after_local,  \* TRUE if an external actor mutated the PR after rui's last local write

    \* Client view of PR #1
    cli_present,        \* BOOLEAN (whether #1 is currently in self.pull_requests)
    cli_state,          \* "Open", "Closed", "Merged"
    cli_draft,          \* BOOLEAN
    cli_auto_merge,     \* BOOLEAN
    cli_scope,          \* "Involved", "AllOpen", "Mine"

    \* Local optimistic mutations table (models self.local_pr_mutations)
    \* Function [Sources -> [present |-> BOOLEAN, removed |-> BOOLEAN, draft |-> "None"|BOOLEAN, auto_merge |-> "None"|BOOLEAN]]
    mutations,

    \* Diagnostic flags
    reverted_local_write,   \* TRUE if a stale response reverted rui's own write without external change
    masked_fresh_external,  \* TRUE if a fresh server response (at srv_ver) after an external change
                            \* was overwritten back to an outdated value by a lingering mutation!
    all_open_saw_absent     \* TRUE once an AllOpen ListRefresh has observed PR #1 absent

vars == <<
    srv_state, srv_draft, srv_auto_merge, srv_ver, srv_history, last_seen_ver,
    last_local_write_ver, last_local_removed, last_local_draft, last_local_auto_merge,
    external_change_after_local,
    cli_present, cli_state, cli_draft, cli_auto_merge, cli_scope,
    mutations, reverted_local_write, masked_fresh_external, all_open_saw_absent
>>

None == "None"
OptVal(b) == IF b THEN "True" ELSE "False"
ListScopes == {"Involved", "AllOpen", "Mine"}
Sources == {"Involved", "AllOpen", "Mine", "Checks"}

EmptyMut == [present |-> FALSE, removed |-> FALSE, draft |-> None, auto_merge |-> None, recorded_ver |-> 0]

IsNonEmptyMut(m) == m.removed \/ m.draft # None \/ m.auto_merge # None

Init ==
    /\ srv_state = "Open"
    /\ srv_draft = FALSE
    /\ srv_auto_merge = FALSE
    /\ srv_ver = 0
    /\ srv_history = (0 :> [state |-> "Open", draft |-> FALSE, auto_merge |-> FALSE])
    /\ last_seen_ver = [s \in Sources |-> 0]
    /\ last_local_write_ver = 0
    /\ last_local_removed = FALSE
    /\ last_local_draft = None
    /\ last_local_auto_merge = None
    /\ external_change_after_local = FALSE
    /\ cli_present = TRUE
    /\ cli_state = "Open"
    /\ cli_draft = FALSE
    /\ cli_auto_merge = FALSE
    /\ cli_scope = "Involved"
    /\ mutations = [s \in Sources |-> EmptyMut]
    /\ reverted_local_write = FALSE
    /\ masked_fresh_external = FALSE
    /\ all_open_saw_absent = FALSE

------------------------------------------------------------------------
(* Local Mutations initiated by rui (pr_mutation.rs:150 record_pr_mutation) *)
------------------------------------------------------------------------

LocalToggleDraft ==
    /\ srv_ver < MaxVer
    /\ srv_state = "Open"
    /\ cli_present
    /\ LET next_draft == ~cli_draft
           nv == srv_ver + 1
       IN
       /\ srv_draft' = next_draft
       /\ srv_ver' = nv
       /\ srv_history' = srv_history @@ (nv :> [state |-> srv_state, draft |-> next_draft, auto_merge |-> srv_auto_merge])
       /\ last_local_write_ver' = nv
       /\ last_local_draft' = OptVal(next_draft)
       /\ external_change_after_local' = FALSE
       /\ cli_draft' = next_draft
       /\ mutations' = [s \in Sources |->
            [present |-> TRUE,
             removed |-> mutations[s].removed,
             draft |-> OptVal(next_draft),
             auto_merge |-> mutations[s].auto_merge,
             recorded_ver |-> nv]]
       /\ UNCHANGED <<srv_state, srv_auto_merge, last_seen_ver, last_local_removed, last_local_auto_merge,
                      cli_present, cli_state, cli_auto_merge, cli_scope,
                      reverted_local_write, masked_fresh_external, all_open_saw_absent>>

LocalToggleAutoMerge ==
    /\ srv_ver < MaxVer
    /\ srv_state = "Open"
    /\ cli_present
    /\ LET next_am == ~cli_auto_merge
           nv == srv_ver + 1
       IN
       /\ srv_auto_merge' = next_am
       /\ srv_ver' = nv
       /\ srv_history' = srv_history @@ (nv :> [state |-> srv_state, draft |-> srv_draft, auto_merge |-> next_am])
       /\ last_local_write_ver' = nv
       /\ last_local_auto_merge' = OptVal(next_am)
       /\ external_change_after_local' = FALSE
       /\ cli_auto_merge' = next_am
       \* Note: record_pr_mutation skips Checks for non-Draft changes (pr_mutation.rs:165)
       /\ mutations' = [s \in Sources |->
            IF s = "Checks" THEN mutations[s]
            ELSE [present |-> TRUE,
                  removed |-> mutations[s].removed,
                  draft |-> mutations[s].draft,
                  auto_merge |-> OptVal(next_am),
                  recorded_ver |-> nv]]
       /\ UNCHANGED <<srv_state, srv_draft, last_seen_ver, last_local_removed, last_local_draft,
                      cli_present, cli_state, cli_draft, cli_scope,
                      reverted_local_write, masked_fresh_external, all_open_saw_absent>>

LocalCloseOrMerge ==
    /\ srv_ver < MaxVer
    /\ srv_state = "Open"
    /\ cli_present
    /\ LET nv == srv_ver + 1 IN
       /\ srv_state' = "Closed"
       /\ srv_ver' = nv
       /\ srv_history' = srv_history @@ (nv :> [state |-> "Closed", draft |-> srv_draft, auto_merge |-> srv_auto_merge])
       /\ last_local_write_ver' = nv
       /\ last_local_removed' = TRUE
       /\ last_local_draft' = None
       /\ last_local_auto_merge' = None
       /\ external_change_after_local' = FALSE
       /\ cli_present' = FALSE
       \* pr_mutation.rs:155-186: clears all previous entries (including Checks), records removed=TRUE for List scopes
       /\ mutations' = [s \in Sources |->
            IF s = "Checks" THEN EmptyMut
            ELSE [present |-> TRUE, removed |-> TRUE, draft |-> None, auto_merge |-> None, recorded_ver |-> nv]]
       /\ UNCHANGED <<srv_draft, srv_auto_merge, last_seen_ver, cli_state, cli_draft, cli_auto_merge, cli_scope,
                      reverted_local_write, masked_fresh_external, all_open_saw_absent>>

------------------------------------------------------------------------
(* External GitHub Changes (another user / browser / bot) *)
------------------------------------------------------------------------

ExternalToggleDraft ==
    /\ srv_ver < MaxVer
    /\ srv_state = "Open"
    /\ LET next_draft == ~srv_draft
           nv == srv_ver + 1
       IN
       /\ srv_draft' = next_draft
       /\ srv_ver' = nv
       /\ srv_history' = srv_history @@ (nv :> [state |-> srv_state, draft |-> next_draft, auto_merge |-> srv_auto_merge])
       /\ external_change_after_local' = TRUE
       /\ UNCHANGED <<srv_state, srv_auto_merge, last_seen_ver,
                      last_local_write_ver, last_local_removed, last_local_draft, last_local_auto_merge,
                      cli_present, cli_state, cli_draft, cli_auto_merge, cli_scope,
                      mutations, reverted_local_write, masked_fresh_external, all_open_saw_absent>>

ExternalClose ==
    /\ srv_ver < MaxVer
    /\ srv_state = "Open"
    /\ LET nv == srv_ver + 1 IN
       /\ srv_state' = "Closed"
       /\ srv_ver' = nv
       /\ srv_history' = srv_history @@ (nv :> [state |-> "Closed", draft |-> srv_draft, auto_merge |-> srv_auto_merge])
       /\ external_change_after_local' = TRUE
       /\ UNCHANGED <<srv_draft, srv_auto_merge, last_seen_ver,
                      last_local_write_ver, last_local_removed, last_local_draft, last_local_auto_merge,
                      cli_present, cli_state, cli_draft, cli_auto_merge, cli_scope,
                      mutations, reverted_local_write, masked_fresh_external, all_open_saw_absent>>

------------------------------------------------------------------------
(* Scope Switch & Background Refreshes (can observe stale OR fresh snapshot v \in 0..srv_ver) *)
------------------------------------------------------------------------

SwitchScope(sc) ==
    /\ sc \in ListScopes
    /\ sc # cli_scope
    /\ cli_scope' = sc
    /\ UNCHANGED <<srv_state, srv_draft, srv_auto_merge, srv_ver, srv_history, last_seen_ver,
                   last_local_write_ver, last_local_removed, last_local_draft, last_local_auto_merge,
                   external_change_after_local,
                   cli_present, cli_state, cli_draft, cli_auto_merge,
                   mutations, reverted_local_write, masked_fresh_external, all_open_saw_absent>>

\* Full PR list refresh landing for cli_scope observing server snapshot at version v
\* Mirrors reconcile_pr_mutations + apply_pr_mutations (pr_mutation.rs:40-110)
ListRefresh(v) ==
    /\ v \in 0..srv_ver
    /\ (AllowNonMonotonicReplicas \/ v >= last_seen_ver[cli_scope])
    /\ LET snap == srv_history[v]
           \* In AllOpen / Involved, Closed PRs are absent from the list; in Mine (history), Closed PRs appear as Closed
           in_response == (snap.state = "Open") \/ (cli_scope = "Mine")
           m == mutations[cli_scope]
           \* Step 1: reconcile_pr_mutations
           new_m ==
             IF ~m.present THEN EmptyMut
             ELSE IF ~in_response THEN
                 IF ~m.removed /\ cli_scope # "AllOpen" THEN m ELSE EmptyMut
             ELSE IF cli_scope = "Mine" /\ snap.state # "Open" THEN
                 EmptyMut
             ELSE IF ~m.removed /\ v > m.recorded_ver THEN
                 EmptyMut
             ELSE
                 LET d == IF m.draft = OptVal(snap.draft) THEN None ELSE m.draft
                     am == IF m.auto_merge = OptVal(snap.auto_merge) THEN None ELSE m.auto_merge
                     cand == [present |-> TRUE, removed |-> m.removed, draft |-> d, auto_merge |-> am, recorded_ver |-> m.recorded_ver]
                 IN IF IsNonEmptyMut(cand) THEN cand ELSE EmptyMut
           new_checks_m ==
             IF cli_scope = "AllOpen" /\ ~in_response THEN EmptyMut
             ELSE mutations["Checks"]
           \* Step 2: apply_pr_mutations
           next_present == in_response /\ ~(new_m.present /\ new_m.removed)
           next_draft == IF new_m.present /\ new_m.draft # None THEN (new_m.draft = "True") ELSE snap.draft
           next_am == IF new_m.present /\ new_m.auto_merge # None THEN (new_m.auto_merge = "True") ELSE snap.auto_merge
           \* Hazard checks:
           \* (a) Did a stale refresh revert our own write (when no external change happened)?
           \*     Note: in Mine (history) scope, a Closed PR legitimately appears as Closed.
           did_revert ==
             ~external_change_after_local /\ last_local_write_ver > 0 /\
             ( (last_local_removed /\ next_present /\ snap.state = "Open")
               \/ (last_local_draft # None /\ next_present /\ OptVal(next_draft) # last_local_draft)
               \/ (last_local_auto_merge # None /\ next_present /\ OptVal(next_am) # last_local_auto_merge) )
           \* (b) Did a FRESH refresh (v = srv_ver) after an external change get masked back to stale value?
           did_mask_external ==
             external_change_after_local /\ v = srv_ver /\ next_present /\
             (next_draft # srv_draft \/ next_am # srv_auto_merge)
       IN
       /\ mutations' = [mutations EXCEPT ![cli_scope] = new_m, !["Checks"] = new_checks_m]
       /\ last_seen_ver' = [last_seen_ver EXCEPT ![cli_scope] = IF v > @ THEN v ELSE @]
       /\ cli_present' = next_present
       /\ cli_state' = snap.state
       /\ cli_draft' = next_draft
       /\ cli_auto_merge' = next_am
       /\ reverted_local_write' = (reverted_local_write \/ did_revert)
       /\ masked_fresh_external' = (masked_fresh_external \/ did_mask_external)
       /\ all_open_saw_absent' = (all_open_saw_absent \/ (cli_scope = "AllOpen" /\ ~in_response))
       /\ UNCHANGED <<srv_state, srv_draft, srv_auto_merge, srv_ver, srv_history,
                      last_local_write_ver, last_local_removed, last_local_draft, last_local_auto_merge,
                      external_change_after_local, cli_scope>>

\* Checks refresh landing for PR #1 observing snapshot v
\* Mirrors apply_ci_checks_updates + reconcile_pr_draft_checks (pr_mutation.rs:112-141)
ChecksRefresh(v) ==
    /\ v \in 0..srv_ver
    /\ (AllowNonMonotonicReplicas \/ v >= last_seen_ver["Checks"])
    /\ cli_present
    /\ LET snap == srv_history[v]
           m == mutations["Checks"]
           new_m ==
             IF ~m.present THEN EmptyMut
             ELSE IF m.draft # None /\ (m.draft = OptVal(snap.draft) \/ v > m.recorded_ver) THEN
                 LET cand == [m EXCEPT !.draft = None]
                 IN IF IsNonEmptyMut(cand) THEN cand ELSE EmptyMut
             ELSE m
           next_draft ==
             IF m.present /\ m.draft # None /\ m.draft # OptVal(snap.draft) /\ ~(v > m.recorded_ver)
             THEN (m.draft = "True")
             ELSE snap.draft
           did_revert ==
             ~external_change_after_local /\ last_local_write_ver > 0 /\
             (last_local_draft # None /\ OptVal(next_draft) # last_local_draft)
           did_mask_external ==
             external_change_after_local /\ v = srv_ver /\ next_draft # srv_draft
       IN
       /\ mutations' = [mutations EXCEPT !["Checks"] = new_m]
       /\ last_seen_ver' = [last_seen_ver EXCEPT !["Checks"] = IF v > @ THEN v ELSE @]
       /\ cli_draft' = next_draft
       /\ reverted_local_write' = (reverted_local_write \/ did_revert)
       /\ masked_fresh_external' = (masked_fresh_external \/ did_mask_external)
       /\ UNCHANGED <<srv_state, srv_draft, srv_auto_merge, srv_ver, srv_history,
                      last_local_write_ver, last_local_removed, last_local_draft, last_local_auto_merge,
                      external_change_after_local, cli_present, cli_state, cli_auto_merge, cli_scope,
                      all_open_saw_absent>>

Next ==
    \/ LocalToggleDraft
    \/ LocalToggleAutoMerge
    \/ LocalCloseOrMerge
    \/ ExternalToggleDraft
    \/ ExternalClose
    \/ \E sc \in ListScopes : SwitchScope(sc)
    \/ \E v \in 0..srv_ver : ListRefresh(v)
    \/ \E v \in 0..srv_ver : ChecksRefresh(v)

Spec == Init /\ [][Next]_vars

------------------------------------------------------------------------
(* Safety Invariants *)
------------------------------------------------------------------------

\* 1. Read-your-writes: stale responses never revert rui's own committed mutations
InvReadYourWrites == ~reverted_local_write

\* 2. Fresh external updates are never masked by a lingering local mutation from another scope
InvFreshExternalNotMasked == ~masked_fresh_external

\* 3. Once a PR is closed externally and AllOpen observes it absent, no Checks mutation leaks forever
InvNoLeakedChecksMutationAfterAllOpenAbsence ==
    all_open_saw_absent => ~mutations["Checks"].present

========================================================================
