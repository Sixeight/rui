------------------- MODULE RenderCacheInvalidation -------------------
(*
 * Formal model of rui's five render-cache version counters and cache freshness.
 *
 * Mirrors:
 *   - crates/rui-tui/src/app/mod.rs
 *       (pr_version, file_version, collapsed_version, comments_version, ci_version,
 *        AnnotatedDiffKey, BreadcrumbKey, DefinitionIndexKey, VisiblePrsCache,
 *        VisibleFilesCache, ImportEdgesCache)
 *   - crates/rui-tui/src/app/getters_cache.rs
 *   - crates/rui-tui/src/app/getters_visibility.rs (import_edges fast/slow path)
 *
 * Captures:
 *   1. Each underlying domain mutation bumps the corresponding version counter(s).
 *   2. Reading any cache validates its composite key and either serves a cached
 *      value or recomputes from the current domain generations.
 *   3. ImportEdgesCache intentionally ignores viewed-only `file_version` bumps
 *      via its content-fingerprint fallback while still invalidating on diff
 *      content changes.
 *)
EXTENDS Naturals

CONSTANTS
    MaxSteps

VARIABLES
    steps,

    \* Ground-truth domain generations
    pr_gen,
    diff_gen,
    viewed_gen,
    collapsed_gen,
    comments_gen,
    ci_gen,
    ignore_whitespace,

    \* App's 5 version counters
    pr_version,
    file_version,
    collapsed_version,
    comments_version,
    ci_version,

    \* Cached entries (present = FALSE means cold cache)
    c_annotated,        \* [present, fv, cmv, civ, ws, dg, cmg, cig, cws]
    c_visible_prs,      \* [present, pv, pg]
    c_visible_files,    \* [present, fv, clv, ws, dg, vg, clg, cws]
    c_definition_idx,   \* [present, fv, ws, dg, cws]
    c_import_edges,     \* [present, fast_fv, fp_dg, dg]

    \* Diagnostic violation flags
    served_stale,
    unnecessary_import_recompute

vars == <<
    steps,
    pr_gen, diff_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen, ignore_whitespace,
    pr_version, file_version, collapsed_version, comments_version, ci_version,
    c_annotated, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
    served_stale, unnecessary_import_recompute
>>

ColdAnnotated == [present |-> FALSE, fv |-> 0, cmv |-> 0, civ |-> 0, ws |-> FALSE,
                  dg |-> 0, cmg |-> 0, cig |-> 0, cws |-> FALSE]
ColdVisiblePrs == [present |-> FALSE, pv |-> 0, pg |-> 0]
ColdVisibleFiles == [present |-> FALSE, fv |-> 0, clv |-> 0, ws |-> FALSE,
                     dg |-> 0, vg |-> 0, clg |-> 0, cws |-> FALSE]
ColdDefIdx == [present |-> FALSE, fv |-> 0, ws |-> FALSE, dg |-> 0, cws |-> FALSE]
ColdImportEdges == [present |-> FALSE, fast_fv |-> 0, fp_dg |-> 0, dg |-> 0]

Init ==
    /\ steps = 0
    /\ pr_gen = 0
    /\ diff_gen = 0
    /\ viewed_gen = 0
    /\ collapsed_gen = 0
    /\ comments_gen = 0
    /\ ci_gen = 0
    /\ ignore_whitespace = FALSE
    /\ pr_version = 0
    /\ file_version = 0
    /\ collapsed_version = 0
    /\ comments_version = 0
    /\ ci_version = 0
    /\ c_annotated = ColdAnnotated
    /\ c_visible_prs = ColdVisiblePrs
    /\ c_visible_files = ColdVisibleFiles
    /\ c_definition_idx = ColdDefIdx
    /\ c_import_edges = ColdImportEdges
    /\ served_stale = FALSE
    /\ unnecessary_import_recompute = FALSE

\* ---- Domain Mutations ----

MutatePrList ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ pr_gen' = pr_gen + 1
    /\ pr_version' = pr_version + 1
    /\ UNCHANGED <<diff_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen, ignore_whitespace,
                   file_version, collapsed_version, comments_version, ci_version,
                   c_annotated, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
                   served_stale, unnecessary_import_recompute>>

MutateDiffContent ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ diff_gen' = diff_gen + 1
    /\ file_version' = file_version + 1
    /\ UNCHANGED <<pr_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen, ignore_whitespace,
                   pr_version, collapsed_version, comments_version, ci_version,
                   c_annotated, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
                   served_stale, unnecessary_import_recompute>>

ToggleFileViewed ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ viewed_gen' = viewed_gen + 1
    /\ file_version' = file_version + 1
    /\ UNCHANGED <<pr_gen, diff_gen, collapsed_gen, comments_gen, ci_gen, ignore_whitespace,
                   pr_version, collapsed_version, comments_version, ci_version,
                   c_annotated, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
                   served_stale, unnecessary_import_recompute>>

ToggleCollapsedDir ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ collapsed_gen' = collapsed_gen + 1
    /\ collapsed_version' = collapsed_version + 1
    /\ UNCHANGED <<pr_gen, diff_gen, viewed_gen, comments_gen, ci_gen, ignore_whitespace,
                   pr_version, file_version, comments_version, ci_version,
                   c_annotated, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
                   served_stale, unnecessary_import_recompute>>

MutateComments ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ comments_gen' = comments_gen + 1
    /\ comments_version' = comments_version + 1
    /\ UNCHANGED <<pr_gen, diff_gen, viewed_gen, collapsed_gen, ci_gen, ignore_whitespace,
                   pr_version, file_version, collapsed_version, ci_version,
                   c_annotated, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
                   served_stale, unnecessary_import_recompute>>

MutateCiAnnotations ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ ci_gen' = ci_gen + 1
    /\ ci_version' = ci_version + 1
    /\ UNCHANGED <<pr_gen, diff_gen, viewed_gen, collapsed_gen, comments_gen, ignore_whitespace,
                   pr_version, file_version, collapsed_version, comments_version,
                   c_annotated, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
                   served_stale, unnecessary_import_recompute>>

ToggleWhitespace ==
    /\ steps < MaxSteps
    /\ steps' = steps + 1
    /\ ignore_whitespace' = ~ignore_whitespace
    /\ UNCHANGED <<pr_gen, diff_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen,
                   pr_version, file_version, collapsed_version, comments_version, ci_version,
                   c_annotated, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
                   served_stale, unnecessary_import_recompute>>

\* ---- Cache Reads ----

ReadAnnotatedDiff ==
    /\ LET hit ==
               /\ c_annotated.present
               /\ c_annotated.fv = file_version
               /\ c_annotated.cmv = comments_version
               /\ c_annotated.civ = ci_version
               /\ c_annotated.ws = ignore_whitespace
           stale ==
               hit /\ ~( /\ c_annotated.dg = diff_gen
                         /\ c_annotated.cmg = comments_gen
                         /\ c_annotated.cig = ci_gen
                         /\ c_annotated.cws = ignore_whitespace )
       IN
       /\ served_stale' = (served_stale \/ stale)
       /\ c_annotated' =
            IF hit THEN c_annotated
            ELSE [present |-> TRUE,
                  fv |-> file_version, cmv |-> comments_version, civ |-> ci_version,
                  ws |-> ignore_whitespace,
                  dg |-> diff_gen, cmg |-> comments_gen, cig |-> ci_gen,
                  cws |-> ignore_whitespace]
    /\ UNCHANGED <<steps, pr_gen, diff_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen,
                   ignore_whitespace, pr_version, file_version, collapsed_version, comments_version,
                   ci_version, c_visible_prs, c_visible_files, c_definition_idx, c_import_edges,
                   unnecessary_import_recompute>>

ReadVisiblePrs ==
    /\ LET hit == c_visible_prs.present /\ c_visible_prs.pv = pr_version
           stale == hit /\ c_visible_prs.pg # pr_gen
       IN
       /\ served_stale' = (served_stale \/ stale)
       /\ c_visible_prs' =
            IF hit THEN c_visible_prs
            ELSE [present |-> TRUE, pv |-> pr_version, pg |-> pr_gen]
    /\ UNCHANGED <<steps, pr_gen, diff_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen,
                   ignore_whitespace, pr_version, file_version, collapsed_version, comments_version,
                   ci_version, c_annotated, c_visible_files, c_definition_idx, c_import_edges,
                   unnecessary_import_recompute>>

ReadVisibleFiles ==
    /\ LET hit ==
               /\ c_visible_files.present
               /\ c_visible_files.fv = file_version
               /\ c_visible_files.clv = collapsed_version
               /\ c_visible_files.ws = ignore_whitespace
           stale ==
               hit /\ ~( /\ c_visible_files.dg = diff_gen
                         /\ c_visible_files.vg = viewed_gen
                         /\ c_visible_files.clg = collapsed_gen
                         /\ c_visible_files.cws = ignore_whitespace )
       IN
       /\ served_stale' = (served_stale \/ stale)
       /\ c_visible_files' =
            IF hit THEN c_visible_files
            ELSE [present |-> TRUE,
                  fv |-> file_version, clv |-> collapsed_version, ws |-> ignore_whitespace,
                  dg |-> diff_gen, vg |-> viewed_gen, clg |-> collapsed_gen,
                  cws |-> ignore_whitespace]
    /\ UNCHANGED <<steps, pr_gen, diff_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen,
                   ignore_whitespace, pr_version, file_version, collapsed_version, comments_version,
                   ci_version, c_annotated, c_visible_prs, c_definition_idx, c_import_edges,
                   unnecessary_import_recompute>>

ReadDefinitionIndex ==
    /\ LET hit ==
               /\ c_definition_idx.present
               /\ c_definition_idx.fv = file_version
               /\ c_definition_idx.ws = ignore_whitespace
           stale ==
               hit /\ ~(c_definition_idx.dg = diff_gen /\ c_definition_idx.cws = ignore_whitespace)
       IN
       /\ served_stale' = (served_stale \/ stale)
       /\ c_definition_idx' =
            IF hit THEN c_definition_idx
            ELSE [present |-> TRUE,
                  fv |-> file_version, ws |-> ignore_whitespace,
                  dg |-> diff_gen, cws |-> ignore_whitespace]
    /\ UNCHANGED <<steps, pr_gen, diff_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen,
                   ignore_whitespace, pr_version, file_version, collapsed_version, comments_version,
                   ci_version, c_annotated, c_visible_prs, c_visible_files, c_import_edges,
                   unnecessary_import_recompute>>

\* Mirrors App::import_edges (getters_visibility.rs):
\* Fast path checks file_version; slow path checks content_fingerprint (diff_gen)
\* and refreshes fast_file_version without recomputing edges.
ReadImportEdges ==
    /\ LET fast_hit == c_import_edges.present /\ c_import_edges.fast_fv = file_version
           fp_hit == ~fast_hit /\ c_import_edges.present /\ c_import_edges.fp_dg = diff_gen
           stale == (fast_hit \/ fp_hit) /\ c_import_edges.dg # diff_gen
           recomputed == ~fast_hit /\ ~fp_hit
           wasteful == recomputed /\ c_import_edges.present /\ c_import_edges.dg = diff_gen
       IN
       /\ served_stale' = (served_stale \/ stale)
       /\ unnecessary_import_recompute' = (unnecessary_import_recompute \/ wasteful)
       /\ c_import_edges' =
            IF fast_hit THEN c_import_edges
            ELSE IF fp_hit THEN [c_import_edges EXCEPT !.fast_fv = file_version]
            ELSE [present |-> TRUE, fast_fv |-> file_version, fp_dg |-> diff_gen, dg |-> diff_gen]
    /\ UNCHANGED <<steps, pr_gen, diff_gen, viewed_gen, collapsed_gen, comments_gen, ci_gen,
                   ignore_whitespace, pr_version, file_version, collapsed_version, comments_version,
                   ci_version, c_annotated, c_visible_prs, c_visible_files, c_definition_idx>>

Next ==
    \/ MutatePrList
    \/ MutateDiffContent
    \/ ToggleFileViewed
    \/ ToggleCollapsedDir
    \/ MutateComments
    \/ MutateCiAnnotations
    \/ ToggleWhitespace
    \/ ReadAnnotatedDiff
    \/ ReadVisiblePrs
    \/ ReadVisibleFiles
    \/ ReadDefinitionIndex
    \/ ReadImportEdges

Spec == Init /\ [][Next]_vars

\* ---- Safety Invariants ----

InvNeverServesStaleCache == ~served_stale

InvNoWastefulImportEdgesRecompute == ~unnecessary_import_recompute

InvVersionCountersCoverGenerations ==
    /\ pr_version >= pr_gen
    /\ file_version >= diff_gen + viewed_gen
    /\ collapsed_version >= collapsed_gen
    /\ comments_version >= comments_gen
    /\ ci_version >= ci_gen

=============================================================================
