# Repository Guidelines

## Project Structure & Module Organization
`rui` is a Rust TUI GitHub PR review client. `src/main.rs` is the CLI entry point; the code lives in the workspace crates `crates/rui-tui`, `crates/rui-core`, and `crates/rui-tree-sitter`.

- `crates/rui-tui/src/app/`: application state, event loop, key handling, and screen transitions
- `crates/rui-tui/src/ui/`: ratatui rendering; review-specific UI is under `crates/rui-tui/src/ui/review_view/`
- `crates/rui-core/src/pipeline/`: diff preprocessing, annotation, substitution, breadcrumbs, CI, and lockfile summarization
- `crates/rui-core/src/github/client/`: GitHub API access and caching
- `crates/rui-core/src/types/` and `crates/rui-core/src/diff_analysis/`: shared domain types such as `DiffFile`, comments, and PR metadata

Tests are inline in each module under `#[cfg(test)]`.

## Build, Test, and Development Commands
- `cargo build`: compile the project
- `cargo test`: run the full test suite
- `cargo test <name>`: run a focused test, for example `cargo test tmux_command_args`
- `cargo run`: start the app against the current GitHub-backed repo
- `cargo run -- --local`: run in local diff mode for the current Git repository
- `cargo clippy`: lint the code
- `cargo fmt -- --check`: verify formatting
- `make pbt` / `make tla` / `make lean` / `make verify`: run property-based tests, TLA+ TLC model checks (`specs/tla/`), and Lean 4 proofs (`specs/lean/`)
- `cargo install --path .`: update the global `rui` binary after finishing changes

Use `cargo test --no-run` as a quick compile check when full execution is unnecessary.

## Coding Style & Naming Conventions
Follow existing Rust style and keep changes small and local. Prefer descriptive snake_case names for functions and variables, and keep screen-specific behavior in the matching file such as `key_review.rs` or `ui/review_view/file_list.rs`.

Do not invent new abstractions for one-off logic. Match surrounding patterns, use `anyhow::Result`, and keep comments rare and evergreen.

## Testing Guidelines
Behavior changes require a failing test first, then the minimum implementation to make it pass. Add tests next to the affected code, using focused names such as `select_editor_root_path_uses_local_root_for_gf_in_local_mode`.

For UI logic, prefer testing pure helpers or count/formatting functions rather than snapshotting terminal output.

## Commit & Pull Request Guidelines
Recent history uses short, imperative subjects. Keep commits scoped to one change, for example `Add CI rerun shortcut in gc popup` or `Open worktree for LEFT lines on gf`.

PRs should explain the user-visible change, list the commands run, and include screenshots for TUI rendering changes such as file lists, popups, or diff views.

## Agent-Specific Workflow
Complete the cycle as: investigate, add/adjust tests, implement, run relevant tests, then `cargo install --path .`. Treat the install step as part of finishing work in this repository.
