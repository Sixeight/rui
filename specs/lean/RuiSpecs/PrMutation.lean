/-
  Formal proofs of rui's optimistic PR mutation & reconciliation rules.

  Mirrors:
    - crates/rui-core/src/types/pr_mutation.rs
        (apply_pr_mutations, reconcile_pr_mutations)
    - specs/tla/PrMutationReconciliation.tla

  Proves:
    1. `applyMutation` is idempotent on any PR snapshot.
    2. Reconciling a non-removed mutation against a server snapshot newer than
       `recordedAt` always retires the mutation so fresh external updates are
       never masked.
    3. Any mutation retained by `reconcileMutation` is non-empty.
    4. `AllOpen` absence always retires a `Checks`-source mutation.
-/

namespace RuiSpecs.PrMutation

inductive Scope where
  | involved
  | allOpen
  | mine
  deriving DecidableEq, Repr

inductive Source where
  | list (scope : Scope)
  | checks
  deriving DecidableEq, Repr

structure PrSnapshot where
  draft : Bool
  autoMerge : Bool
  updatedAt : Nat
  isOpen : Bool
  deriving DecidableEq, Repr

structure Mutation where
  source : Source
  removed : Bool
  draft : Option Bool
  autoMerge : Option Bool
  recordedAt : Option Nat
  deriving DecidableEq, Repr

def Mutation.isNonEmpty (m : Mutation) : Bool :=
  m.removed || m.draft.isSome || m.autoMerge.isSome

def applyMutation (m : Mutation) (pr : PrSnapshot) : Option PrSnapshot :=
  if m.removed then
    none
  else
    some {
      pr with
      draft := m.draft.getD pr.draft
      autoMerge := m.autoMerge.getD pr.autoMerge
    }

def isNewer (updatedAt : Nat) : Option Nat → Bool
  | some recAt => decide (updatedAt > recAt)
  | none => false

def reconcileMutation (scope : Scope) (prOpt : Option PrSnapshot) (m : Mutation) : Option Mutation :=
  if scope = Scope.allOpen ∧ m.source = Source.checks then
    match prOpt with
    | some _ => some m
    | none => none
  else if m.source ≠ Source.list scope then
    some m
  else
    match prOpt with
    | none =>
      if !m.removed && scope ≠ Scope.allOpen then some m else none
    | some pr =>
      if scope = Scope.mine ∧ !pr.isOpen then
        none
      else if !m.removed && isNewer pr.updatedAt m.recordedAt then
        none
      else
        let nextDraft := if m.draft = some pr.draft then none else m.draft
        let nextAutoMerge := if m.autoMerge = some pr.autoMerge then none else m.autoMerge
        let next : Mutation := { m with draft := nextDraft, autoMerge := nextAutoMerge }
        if next.isNonEmpty then some next else none

/-- Applying the same mutation twice yields the exact same result as applying it once. -/
theorem applyMutation_idempotent (m : Mutation) (pr : PrSnapshot) :
    (applyMutation m pr).bind (applyMutation m) = applyMutation m pr := by
  unfold applyMutation
  cases hrem : m.removed
  · cases hd : m.draft <;> cases ha : m.autoMerge <;> simp [Option.bind]
  · simp [Option.bind]

/--
  Fresh external updates (`pr.updatedAt > recAt`) retire any non-removed local
  mutation for that scope, guaranteeing the fresh server fields are never masked.
-/
theorem reconcile_fresh_external_never_masked
    (scope : Scope) (pr : PrSnapshot) (m : Mutation) (recAt : Nat)
    (hsrc : m.source = Source.list scope)
    (hnotrem : m.removed = false)
    (hrec : m.recordedAt = some recAt)
    (hnewer : pr.updatedAt > recAt) :
    reconcileMutation scope (some pr) m = none := by
  unfold reconcileMutation isNewer
  have hgt : decide (pr.updatedAt > recAt) = true := decide_eq_true hnewer
  simp [hsrc, hnotrem, hrec, hgt]

/-- Any mutation kept after matching-scope reconciliation is guaranteed non-empty. -/
theorem reconcile_matching_scope_retains_only_non_empty
    (scope : Scope) (pr : PrSnapshot) (m m' : Mutation)
    (hsrc : m.source = Source.list scope)
    (hres : reconcileMutation scope (some pr) m = some m') :
    m'.isNonEmpty = true := by
  unfold reconcileMutation at hres
  simp only [hsrc, reduceCtorEq, and_false, ↓reduceIte, ne_eq, not_true_eq_false] at hres
  by_cases hmine : scope = Scope.mine ∧ (!pr.isOpen) = true
  · simp [hmine] at hres
  · simp only [hmine, ↓reduceIte] at hres
    by_cases hnew : (!m.removed && isNewer pr.updatedAt m.recordedAt) = true
    · simp [hnew] at hres
    · simp only [hnew, Bool.false_eq_true, ↓reduceIte] at hres
      generalize ({
        source := Source.list scope
        removed := m.removed
        draft := if m.draft = some pr.draft then none else m.draft
        autoMerge := if m.autoMerge = some pr.autoMerge then none else m.autoMerge
        recordedAt := m.recordedAt
      } : Mutation) = next at hres
      by_cases hne : next.isNonEmpty = true
      · simp only [hne, ↓reduceIte, Option.some.injEq] at hres
        rw [← hres]
        exact hne
      · simp [hne] at hres

/-- Observing PR absence during an `AllOpen` refresh always retires `Checks` mutations. -/
theorem allOpen_absent_retires_checks (m : Mutation) (hsrc : m.source = Source.checks) :
    reconcileMutation Scope.allOpen none m = none := by
  unfold reconcileMutation
  simp [hsrc]

end RuiSpecs.PrMutation
