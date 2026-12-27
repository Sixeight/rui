/-
  Formal proofs of rui's multi-process SessionStore merge semantics.

  Mirrors:
    - crates/rui-tui/src/session.rs (SessionStore::save_to)

  Models a session store as a partial map `K → Option V` and `merge disk local`
  as right-biased overlay (matching `for (k, v) in local { merged.insert(k, v) }`).

  Proves:
    1. Disjoint disk entries from another rui process are never dropped.
    2. Local entries always override stale on-disk entries for the same key.
    3. Merging is associative across arbitrary process save orders.
    4. Re-saving the same snapshot is idempotent.
-/

namespace RuiSpecs.SessionMerge

abbrev SessionMap (K V : Type) := K → Option V

/-- Right-biased merge matching `SessionStore::save_to`. -/
def merge {K V : Type} (disk localMap : SessionMap K V) : SessionMap K V :=
  fun k =>
    match localMap k with
    | some v => some v
    | none => disk k

theorem merge_preserves_disjoint_disk_entry
    {K V : Type} (disk localMap : SessionMap K V) (k : K)
    (hdisjoint : localMap k = none) :
    merge disk localMap k = disk k := by
  unfold merge
  rw [hdisjoint]

theorem merge_local_wins
    {K V : Type} (disk localMap : SessionMap K V) (k : K) (v : V)
    (hlocal : localMap k = some v) :
    merge disk localMap k = some v := by
  unfold merge
  rw [hlocal]

theorem merge_assoc
    {K V : Type} (a b c : SessionMap K V) :
    merge (merge a b) c = merge a (merge b c) := by
  funext k
  unfold merge
  cases hc : c k <;> cases hb : b k <;> rfl

theorem merge_idempotent
    {K V : Type} (a : SessionMap K V) :
    merge a a = a := by
  funext k
  unfold merge
  cases ha : a k <;> rfl

end RuiSpecs.SessionMerge
