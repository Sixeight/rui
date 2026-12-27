# Formal Methods & Property-Based Testing

`rui` layers three complementary verification tools so each class of bug is caught at the right abstraction level:

| Layer | Tool | Strength | Entry Point |
| --- | --- | --- | --- |
| Implementation inputs & stateful models | `proptest` (PBT) | Fast randomized counterexamples & shrinking directly on Rust code | `make pbt` / `cargo test` |
| Concurrent / async / UI state machines | TLA+ (TLC) | Exhaustive finite-state exploration of interleavings & invariants | `make tla` / `./scripts/verify-tla.sh` |
| Pure algorithms & algebraic invariants | Lean 4 (`lake`) | Machine-checked proofs over unbounded inputs (no finite bound) | `make lean` / `./scripts/verify-lean.sh` |

Run all three layers together:

```sh
make verify
```

## Coverage Matrix

| Domain | Rust Implementation | PBT (`proptest`) | TLA+ (`specs/tla/`) | Lean 4 (`specs/lean/RuiSpecs/`) |
| --- | --- | --- | --- | --- |
| PR mutation reconciliation | `crates/rui-core/src/types/pr_mutation.rs` | `pr_mutation_reconciliation_invariants_hold_under_arbitrary_sequences` | `PrMutationReconciliation.tla` | `PrMutation.lean` |
| Diff parsing & pipeline | `crates/rui-core/src/diff_analysis/parse.rs`, `moved.rs`, `pipeline/ci.rs`, `pipeline/density.rs` | `from_patch_*`, `parse_hunk_*`, `filter_whitespace_hunks_*`, `lookup_ci_annotations_matches_linear_scan`, `detect_moved_code_*`, `density_noise_*` | — | `CiLookup.lean` |
| PR grouping, CI priority & readiness | `crates/rui-core/src/types/pr_groups.rs`, `pr.rs`, `readiness.rs` | `pr_groups_state_machine_preserves_invariants`, `check_run_sort_priority_*`, `readiness_overview_summary_*` | — | `CheckPriority.lean` |
| TUI state, cache invalidation & sessions | `crates/rui-tui/src/app/`, `crates/rui-tui/src/session.rs` | `annotated_diff_cache_never_returns_stale_entry_*`, `session_store_concurrent_merge_*` | `AsyncOperationScheduler.tla`, `ScreenOverlayConsistency.tla`, `AgentTerminalAndSwitcher.tla`, `RenderCacheInvalidation.tla` | `SessionMerge.lean` |

## Running Each Tool

### Property-Based Testing (`proptest`)

Property tests run automatically inside `cargo test`. To run only the property suites:

```sh
make pbt
```

When `proptest` finds a failing seed it writes a regression entry under `proptest-regressions/`. Keep regression files for real bugs so they stay covered on every test run.

### TLA+ Model Checking (TLC)

Requires Java 21+ on `PATH`. `scripts/verify-tla.sh` automatically downloads and caches `tla2tools.jar` under `${XDG_CACHE_HOME:-$HOME/.cache}/rui/tools/`:

```sh
make tla
# Or run a single specification:
./scripts/verify-tla.sh RenderCacheInvalidation
```

Override the jar path with `TLA2TOOLS_JAR=/path/to/tla2tools.jar` if running offline.

### Lean 4 Proofs

Requires `elan` / `lake` (Lean 4). The toolchain version is pinned in `specs/lean/lean-toolchain`:

```sh
make lean
```

All theorems under `specs/lean/RuiSpecs/` are proven without `sorry` and without external package dependencies so `lake build` finishes in a few seconds.
