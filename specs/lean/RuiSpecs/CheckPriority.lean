/-
  Formal proofs of rui's CI check priority and PR attention ranking.

  Mirrors:
    - crates/rui-core/src/types/pr.rs
        (CheckRun::is_running, CheckRun::sort_priority, PrAttention::sort_rank)

  Proves:
    1. `CheckRun.sortPriority` is always bounded in `0..=7`.
    2. Strict hierarchy: `Failure < Pending < Unknown < Success` for every
       combination of status, conclusion, and timestamps.
    3. `PrAttention.sortRank` is injective (defines a strict total order).
-/

namespace RuiSpecs.CheckPriority

inductive ChecksState where
  | failure
  | pending
  | unknown
  | success
  deriving DecidableEq, Repr

inductive CheckStatus where
  | empty
  | waiting
  | inProgress
  | other
  deriving DecidableEq, Repr

inductive CheckConclusion where
  | cancelled
  | neutral
  | skipped
  | other
  deriving DecidableEq, Repr

structure CheckRun where
  state : ChecksState
  status : CheckStatus
  conclusion : CheckConclusion
  hasStarted : Bool
  hasCompleted : Bool
  deriving DecidableEq, Repr

def CheckRun.isRunning (c : CheckRun) : Bool :=
  match c.state with
  | ChecksState.pending =>
    match c.status with
    | CheckStatus.empty => c.hasStarted && !c.hasCompleted
    | CheckStatus.inProgress => true
    | CheckStatus.waiting | CheckStatus.other => false
  | _ => false

def CheckRun.sortPriority (c : CheckRun) : Nat :=
  match c.state with
  | ChecksState.failure =>
    match c.conclusion with
    | CheckConclusion.cancelled => 1
    | _ => 0
  | ChecksState.pending =>
    if c.status = CheckStatus.waiting then 2
    else if c.isRunning then 3
    else 4
  | ChecksState.unknown => 5
  | ChecksState.success =>
    match c.conclusion with
    | CheckConclusion.neutral | CheckConclusion.skipped => 7
    | _ => 6

theorem sortPriority_le_seven (c : CheckRun) : c.sortPriority ≤ 7 := by
  cases c with
  | mk st status concl hs hc =>
    cases st <;> cases status <;> cases concl <;> cases hs <;> cases hc <;> decide

theorem failure_lt_pending (f p : CheckRun)
    (hf : f.state = ChecksState.failure) (hp : p.state = ChecksState.pending) :
    f.sortPriority < p.sortPriority := by
  cases f with
  | mk fst fs fc fhs fhc =>
    cases p with
    | mk pst ps pc phs phc =>
      subst hf; subst hp
      cases fs <;> cases fc <;> cases fhs <;> cases fhc <;>
        cases ps <;> cases pc <;> cases phs <;> cases phc <;> decide

theorem pending_lt_unknown (p u : CheckRun)
    (hp : p.state = ChecksState.pending) (hu : u.state = ChecksState.unknown) :
    p.sortPriority < u.sortPriority := by
  cases p with
  | mk pst ps pc phs phc =>
    cases u with
    | mk ust us uc uhs uhc =>
      subst hp; subst hu
      cases ps <;> cases pc <;> cases phs <;> cases phc <;>
        cases us <;> cases uc <;> cases uhs <;> cases uhc <;> decide

theorem unknown_lt_success (u s : CheckRun)
    (hu : u.state = ChecksState.unknown) (hs : s.state = ChecksState.success) :
    u.sortPriority < s.sortPriority := by
  cases u with
  | mk ust us uc uhs uhc =>
    cases s with
    | mk sst ss sc shs shc =>
      subst hu; subst hs
      cases us <;> cases uc <;> cases uhs <;> cases uhc <;>
        cases ss <;> cases sc <;> cases shs <;> cases shc <;> decide

inductive PrAttention where
  | respond
  | fix
  | ready
  | waiting
  | parked
  | loading
  deriving DecidableEq, Repr

def PrAttention.sortRank : PrAttention → Nat
  | .respond => 6
  | .fix => 5
  | .ready => 4
  | .loading => 3
  | .waiting => 2
  | .parked => 1

theorem prAttention_sortRank_injective (a b : PrAttention)
    (h : a.sortRank = b.sortRank) : a = b := by
  cases a <;> cases b <;> first | rfl | contradiction

end RuiSpecs.CheckPriority
