# CLAUDE.md

**rui** is a Rust TUI GitHub PR review client (rendered with `ratatui` + `crossterm`).

GitHub access uses `reqwest` against the GitHub API directly (`crates/rui-core/src/github/client/`). Authentication tokens come from `gh auth token`, so an authenticated `gh` binary must be on `PATH`. Passing `--local` reviews the current Git repository's working tree / branch diff without GitHub. Configuration is loaded from `$XDG_CONFIG_HOME/rui/config.toml` (default `~/.config/rui/config.toml`; see `crates/rui-tui/src/config.rs`).

See `AGENTS.md` for build/test commands, commit/PR conventions, and testing guidelines (including running `cargo install --path .` after finishing changes).

## Gotchas

Only non-obvious constraints that are not immediately clear from reading the directory layout are listed here.

### Shape of `App`

- The files under `crates/rui-tui/src/app/` are `impl App` split across files (`getters*` = `&self`, `state*` = `&mut self`, `run*` = event loop), while cohesive overlay/subsystem state lives in dedicated structs (`crates/rui-tui/src/app/overlay_state.rs`, `cache_versions.rs`, `lru.rs`, `image_cache.rs`, `pending_action.rs`) and cursor-indexed diff maps live in a single `RefCell<DiffCursorMaps>` (`crates/rui-tui/src/ui/review_view/diff_cursor_maps.rs`).
- Screen dispatch lives in `App::draw` (`crates/rui-tui/src/app/app_init.rs`), not `ui::draw`. There are only two `Screen` variants: `List` and `Review(usize)`.
- Shared popups (draft confirmation, merge, foreground operation) are defined in `crates/rui-tui/src/ui/review_view/popups/` and invoked from the List screen (`crates/rui-tui/src/ui/list/`).
- Direct UI rendering input is `AnnotatedLine` (`crates/rui-core/src/pipeline/types.rs`), separate from raw `DiffHunk` / `DiffLine` (`crates/rui-core/src/diff_analysis/diff.rs`).

### Adding Keybindings

- **Write Shift+letter bindings as `Char(uppercase)`**. Kitty protocol's `Char(lowercase)+SHIFT` is normalized at the start of `handle_key` (`crates/rui-tui/src/app/keys.rs`), so `Char('a')+SHIFT` is unreachable.
- Three places the compiler will not catch if you forget to register a new binding or overlay: `HELP_ROOT_*` tables in `crates/rui-tui/src/app/keymap.rs` (separate from footer `ROOT_*` tables; omitting it makes the key work but hides it from help), `active_overlay()` (omitting it lets keypresses leak underneath a visible popup), and the `Screen` match in `crates/rui-tui/src/app/mouse.rs` (independent of keyboard handling).
- Keep local-mode visibility aligned between `HelpScope` (`Always` / `GitHubOnly` / `LocalOnly`) in `crates/rui-tui/src/app/keymap.rs` and the handlers in `crates/rui-tui/src/app/key_review.rs` (unit tests enforce consistency).
- **Whether `Shift+Enter` reaches `rui` depends on tmux configuration and cannot be fixed from inside the app.** Under tmux `extended-keys on`, tmux only sends modified keys when it considers them requested, and it does not treat the Kitty sequence `rui` pushes (`CSI > 7 u`) as such a request (and tmux latches this per-pane at creation time, so switching to `always` requires a new pane). **Do not try to work around this by emitting `CSI > 4 ; 2 m` (`modifyOtherKeys`)** — doing so previously caused ~60% of normal keypresses to be dropped through tmux. Recommend `Ctrl+J` as the universal newline fallback.

### Diff Pipeline

- **Modules under `crates/rui-core/src/pipeline/` are not a uniform chain of stages.** `DefaultAnnotationPipeline::default` only registers `AnnotateStage` plus the two order-independent analyze stages (`AdaptiveContextStage`, `BreadcrumbStage`). `preprocess` is called directly by callers, `tokenize`/`substitution` run inside annotate, `ci` is injected externally as `ci_map`, and `lockfile` runs during parsing in `DiffFile::from_patch`.
- The real ordering invariant is **`diff_idx` identity**. Because the whitespace filter renumbers lines, `moved_code` must be computed under the same whitespace mode, and cache keys must include `ignore_whitespace` (`crates/rui-tui/src/app/getters_cache.rs`).
- `lookup_ci_annotations` (`crates/rui-core/src/pipeline/ci.rs`, called from `crates/rui-core/src/pipeline/annotate.rs`) uses `partition_point` assuming `CiAnnotationMap` is sorted by `start_line`. Building the map by hand instead of via `build_annotation_map` silently drops CI annotations.
- `comment_map` uses `usize::MAX` as the key for file-level comments (`crates/rui-core/src/pipeline/annotate.rs`). Do not assume keys are line indices.
- Breadcrumbs read actual files from the worktree and are **silently skipped** when `worktree_path` is absent (`BreadcrumbStage` → `local::read_file_content`). Language detection dispatches by extension (`rs`/`ts`/`tsx`/`js`/`jsx`/`mjs`/`cjs`/`go`/`py`), and `.tsx` uses the TypeScript grammar.

### Caches & Persistence

- Render cache invalidation relies on **five version counters** encapsulated in `CacheVersions` (`crates/rui-tui/src/app/cache_versions.rs`): `prs`, `files`, `collapsed`, `comments`, and `ci` (mutated via `bump_*()`). Bumping the wrong counter serves stale data. `ImportEdgesCache` intentionally ignores `files` so marking files viewed does not recompute edges.
- The PR list cache lives at `~/.cache/rui/{owner}_{repo}/pr_list.json` (6h TTL). Bump `PR_CACHE_SCHEMA` (`crates/rui-core/src/github/client/cache.rs`) whenever the serde shape of `PullRequest` changes.
- `SessionStore::save_to` (`crates/rui-tui/src/session.rs`) **merges with the on-disk file before writing** because multiple `rui` processes across repos share `$XDG_STATE_HOME/rui/session.json` (default `~/.local/state/rui/session.json`, with legacy fallback from `~/.config/rui/session.json`). Naive full overwrites would wipe other repos' sessions.
- Persistence failures are silent (early return). Both session and cache files use atomic temp-file + `sync_all` + rename writes.
- ETags are used only as a **background polling trigger** on one PR comments endpoint (`check_etag` in `crates/rui-core/src/github/client/comments.rs`), not for general bandwidth caching. Always discard the ETag on PR switch (guarded by `etag_from_a_previous_pr_is_discarded`).

### Performance

- Moved-code detection and annotation run on `spawn_blocking`. Large PRs defer moved-code detection (`should_defer_moved_detection`, default `defer_moved_detection = true`, 3000 lines / 80 files threshold). `PerformanceMode` (`Balanced` / `Quality` / `Speed`) overrides these knobs via `moved_policy_by_mode` (`crates/rui-tui/src/app/run_support.rs`).
- Changes to `classify_importance()` (`crates/rui-core/src/pipeline/annotate.rs`) affect gutter characters, gutter colors, dimmed lines, and signal-density folding. Adaptive context folding does not consult importance — it depends only on hunk size and distance.

### Miscellaneous

- Lockfile **detection and summarization are separate** (`crates/rui-core/src/diff_analysis/lockfile.rs`). `is_lock_file` recognizes 8 lockfile types (including `yarn.lock`, `pnpm-lock.yaml`, `Gemfile.lock`, `poetry.lock`, `composer.lock`), while `summarize_lock_file` currently summarizes `Cargo.lock`, `package-lock.json`, and `go.sum` (others return `None`).
- Error handling uses `anyhow::Result` throughout (no custom error enums).
- `panic = "abort"` is enabled only in `[profile.release]`. Debug/test builds unwind, so code relying on `catch_unwind` will pass `cargo test` and abort in release builds.
- External crates maintained alongside `rui`: `mat` (Markdown rendering, indirectly depending on `ma`) and `git-waku` (worktree management and tool command resolution).
- When `OTEL_EXPORTER_OTLP_ENDPOINT` is set, OpenTelemetry traces and metrics are exported over OTLP/gRPC.
