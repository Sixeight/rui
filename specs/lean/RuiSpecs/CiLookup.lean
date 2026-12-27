/-
  Formal proof of rui's CI annotation line lookup.

  Mirrors:
    - crates/rui-core/src/pipeline/ci.rs (build_annotation_map, lookup_ci_annotations)
    - crates/rui-core/src/pipeline/annotate.rs

  Proves:
    1. When annotations are sorted by `startLine`, scanning the prefix where
       `startLine ≤ n` and filtering `n ≤ endLine` is exact (matches a full
       linear scan over all annotations).
    2. The previous bug (partitioning on `endLine < n` on a `startLine`-sorted
       slice) has a concrete counterexample.
-/

namespace RuiSpecs.CiLookup

structure CiAnnotation where
  startLine : Nat
  endLine : Nat
  deriving DecidableEq, Repr

/-- Exact specification: all annotations whose inclusive span covers `n`. -/
def coversLine (n : Nat) (a : CiAnnotation) : Bool :=
  decide (a.startLine ≤ n ∧ n ≤ a.endLine)

def linearLookup (anns : List CiAnnotation) (n : Nat) : List CiAnnotation :=
  anns.filter (coversLine n)

/--
  Optimized algorithm corresponding to:
    let end = anns.partition_point(|a| a.start_line <= n);
    anns[..end].iter().filter(|a| a.end_line >= n).collect()
-/
def fastLookup (anns : List CiAnnotation) (n : Nat) : List CiAnnotation :=
  (anns.takeWhile (fun a => decide (a.startLine ≤ n))).filter (fun a => decide (n ≤ a.endLine))

/-- Predicate that a list of annotations is sorted in non-decreasing `startLine` order. -/
inductive SortedByStart : List CiAnnotation → Prop where
  | nil : SortedByStart []
  | singleton (a : CiAnnotation) : SortedByStart [a]
  | cons {a b : CiAnnotation} {rest : List CiAnnotation}
      (hab : a.startLine ≤ b.startLine)
      (hrest : SortedByStart (b :: rest)) :
      SortedByStart (a :: b :: rest)

private theorem filter_empty_of_all_start_gt
    {n : Nat} :
    ∀ {anns : List CiAnnotation},
      SortedByStart anns →
      (∀ a, a ∈ anns → n < a.startLine) →
      linearLookup anns n = []
  | [], _, _ => rfl
  | a :: rest, hsorted, hgt => by
    have ha : n < a.startLine := hgt a (by simp)
    have hcov : coversLine n a = false := by
      unfold coversLine
      simp [Nat.not_le.mpr ha]
    have hrest_sorted : SortedByStart rest := by
      cases hsorted with
      | singleton _ => exact SortedByStart.nil
      | cons _ hr => exact hr
    have hrest_gt : ∀ x, x ∈ rest → n < x.startLine := by
      intro x hx
      exact hgt x (by simp [hx])
    simp only [linearLookup, List.filter_cons, hcov, Bool.false_eq_true, ↓reduceIte]
    exact filter_empty_of_all_start_gt hrest_sorted hrest_gt

private theorem all_start_gt_of_head_gt
    {n : Nat} :
    ∀ {a : CiAnnotation} {rest : List CiAnnotation},
      SortedByStart (a :: rest) →
      n < a.startLine →
      ∀ x, x ∈ a :: rest → n < x.startLine
  | a, [], _, hlt, x, hx => by
    simp at hx
    subst hx
    exact hlt
  | a, b :: rest, SortedByStart.cons hab hrest, hlt, x, hx => by
    simp at hx
    rcases hx with rfl | hx
    · exact hlt
    · have hb : n < b.startLine := Nat.lt_of_lt_of_le hlt hab
      exact all_start_gt_of_head_gt hrest hb x (by simp [hx])

/-- Main correctness theorem: `fastLookup` equals `linearLookup` on every `startLine`-sorted list. -/
theorem fastLookup_eq_linearLookup
    {anns : List CiAnnotation} {n : Nat}
    (hsorted : SortedByStart anns) :
    fastLookup anns n = linearLookup anns n := by
  induction anns with
  | nil => rfl
  | cons a rest ih =>
    have hrest_sorted : SortedByStart rest := by
      cases hsorted with
      | singleton _ => exact SortedByStart.nil
      | cons _ hr => exact hr
    by_cases hstart : a.startLine ≤ n
    · have hdec : decide (a.startLine ≤ n) = true := decide_eq_true hstart
      unfold fastLookup linearLookup at *
      simp only [List.takeWhile_cons, hdec, ↓reduceIte, List.filter_cons, coversLine]
      by_cases hend : n ≤ a.endLine
      · have hdec_end : decide (n ≤ a.endLine) = true := decide_eq_true hend
        have hdec_both : decide (a.startLine ≤ n ∧ n ≤ a.endLine) = true :=
          decide_eq_true ⟨hstart, hend⟩
        simp only [hdec_end, hdec_both, ↓reduceIte]
        exact congrArg (a :: ·) (ih hrest_sorted)
      · have hdec_end : decide (n ≤ a.endLine) = false := decide_eq_false hend
        have hdec_both : decide (a.startLine ≤ n ∧ n ≤ a.endLine) = false :=
          decide_eq_false (fun h => hend h.2)
        simp only [hdec_end, hdec_both, Bool.false_eq_true, ↓reduceIte]
        exact ih hrest_sorted
    · have hgt : n < a.startLine := Nat.lt_of_not_ge hstart
      have hdec : decide (a.startLine ≤ n) = false := decide_eq_false hstart
      have hfast : fastLookup (a :: rest) n = [] := by
        unfold fastLookup
        simp [hdec]
      have hlin : linearLookup (a :: rest) n = [] :=
        filter_empty_of_all_start_gt hsorted (all_start_gt_of_head_gt hsorted hgt)
      rw [hfast, hlin]

/-- Counterexample showing why dropping on `endLine < n` fails on `startLine`-sorted input. -/
def buggyEndLineLookup (anns : List CiAnnotation) (n : Nat) : List CiAnnotation :=
  (anns.dropWhile (fun a => decide (a.endLine < n))).takeWhile (fun a => decide (a.startLine ≤ n))

theorem buggyEndLineLookup_incorrect :
    ∃ anns n, SortedByStart anns ∧ buggyEndLineLookup anns n ≠ linearLookup anns n := by
  refine ⟨[⟨1, 10⟩, ⟨2, 3⟩], 5, ?_, ?_⟩
  · exact SortedByStart.cons (by decide) (SortedByStart.singleton _)
  · decide

end RuiSpecs.CiLookup
