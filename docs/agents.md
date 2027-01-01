# Background Agents & Multiplexer Integrations

Background Agent features are **optional**. Core GitHub PR review and `--local` mode work without Claude Code or a multiplexer.

## PR Background Agents (`ba` / `bw`)

`ba` prepares the selected PR's worktree and starts a background Agent session (Claude Code by default, or any CLI configured under `[agent]`). For GitHub PR worktrees with multiple remotes, `rui` lets you pick the remote before fetching.

Before launch, you can enter an optional initial prompt:
- `Enter` starts the session
- `Ctrl/Shift+Enter` inserts a newline
- `Tab` / `Shift+Tab` cycles configured prompt templates (`[snippets].agent_authored_pr` / `[snippets].agent_review_pr`)
- `Esc` cancels

Prompts can carry a `when` condition (`conflicting`, `checks_failed`, `unresolved_threads`, `changes_requested`, `draft`); the input pre-fills with the first matching prompt.

When a session already exists for a PR, `ba` attaches to it in an embedded right-hand terminal panel (powered by Ghostty's VT engine, requiring no external multiplexer). Background sessions keep running after `rui` or the panel closes.

- Press `bw` to open or select a separate `tmux`, `rex`, or `[multiplexer]` window for the session.
- To detach a windowed session back to the background without stopping it, press `d` in the Agent list, choose **Detach Agent to background** from `a`, or run `rui detach` inside that Rex pane.
- Choose **Stop background Agent** from `a` (or `x` in the Agent list) to stop a session after confirming. Conversations and worktree changes are preserved.
- While `rui` runs, it automatically stops background sessions whose PRs are confirmed merged (checked immediately on merge/refresh and every 30 seconds otherwise).

### Requirements & status indicators

- **Backends (`[agent].backend`)**:
  - `rex`: hosts any configured Agent CLI in detached Rex terminal blocks and tracks status via OSC 7501 (`program_status`).
  - `claude`: uses Claude Code's native `--bg`, `agents --json --all`, `attach`, and `stop` (requires the worktree to be trusted by Claude Code).
  - `tmux`: hosts any configured Agent CLI on a dedicated `tmux -L rui-agents` server socket (auto-selected on `auto` when Rex is unavailable and a non-Claude CLI is configured).
  - `command`: delegates session lifecycle to an external adapter CLI (`[agent].backend_command`).
- **Agent CLIs (`[agent].command` / `[agent].preset`)**: built-in presets for `claude`, `codex`, `antigravity` (`agy`), and `opencode` (auto-detected from the binary name), plus `custom` with `{prompt}` / `{system_prompt}` / `{mcp_config}` / `{cwd}` / `{identity}` / `{rui_bin}` / `{repo}` / `{branch}` / `{pr}` placeholders and `RUI_AGENT_*` environment variables.
- PR list indicators: yellow `⚙` (working), bold red `?` (input needed — footer shows `? input needed · ba: respond`), green `⚙` (done).
- Background execution is independent of `[tools].agent` (which controls foreground `ba` in `--local` mode).

### External Agent Backend Adapter (`[agent].backend = "command"`)

To plug in another session manager (Zellij, screen, remote host, custom orchestrator, etc.):

```toml
[agent]
backend = "command"
backend_command = ["rui-agent-backend"]
command = ["codex"] # optional: passed after `--` to `launch` and used for `bp`
```

`rui` invokes the adapter directly with:
- `<cmd...> sessions` — prints JSON array `[{"identity": "...", "cwd": "...", "state": "working|blocked|done|error|idle", "started_at": 0, "in_window": false}]`
- `<cmd...> launch --identity <id> --kind <pr|worktree|repo> --cwd <dir> [--branch <b>] [--owner <o>] [--repo <r>] [--pr <n>] --system-prompt <text> [--prompt <text>] [--mcp-config <json>] [-- <agent_argv...>]` — optional JSON stdout `{"identity": "...", "created": true, "initial_prompt_error": null}` (also sets `RUI_AGENT_*` env vars)
- `<cmd...> attach-target --identity <id>` — prints JSON `{"program": "...", "args": [...], "cwd": "...", "session_key": "..."}`
- `<cmd...> logs --identity <id>` — prints recent output text
- `<cmd...> send-prompt --identity <id> --prompt <text>` — sends a prompt to a running session (also sets `RUI_AGENT_IDENTITY` and `RUI_AGENT_PROMPT` env vars)
- `<cmd...> stop --identity <id>` — exits 0 on success

## Sending Prompts with Screen Context (`bm`)

Press `bm` on the PR list or review screen (including `--local` mode) to send a prompt to a running background Agent with the current screen context attached in a `<rui_context>` block:

- **Diff view**: includes the PR or local diff metadata, file path, enclosing symbol scope, and either the selected line range (`Space`) or cursor line with diff signs and line numbers (or the inline review comment thread when the cursor is on a thread).
- **File list / Overview / PR list**: includes the selected file or directory, PR description excerpt, or selected/marked PRs.
- **Target selection**: defaults to the currently visible embedded Agent panel, then an Agent running in the current checkout/PR, then the repo Agent; press `Tab` / `Shift+Tab` inside the popup to switch between running Agents. In `--local` mode, `rui` discovers running background sessions on demand when `bm` is opened.
- **Delivery**: works headlessly on `rex` (via `com.superlogical.terminal.input`), `tmux` (via bracketed `paste-buffer -p` + `Enter`), and `command` (`send-prompt`). On the native `claude` backend, open the Agent panel (`ba`) first so `rui` can deliver input through the attached terminal.

## Agent List (`Tab` / `bl`) & Worktrees (`n` / `N`)

Press `Tab` or `bl` on the PR list to open the full-screen Agent list (`Tab` returns to the PR list). It restores rui-managed sessions across restarts and refreshes every 2 seconds while open.

- `/` filters by branch, worktree path, PR number/title, identity, or state.
- `v` toggles the selected Agent's preview (worktree, uncommitted files/tracked lines, unpushed commits, review details, elapsed time, and recent output, refreshed every 5 seconds).
- `n` picks an existing worktree to start or reuse a session (without switching branches).
- `N` creates a new Git worktree for a branch name and launches an Agent (respecting Git `waku.*` settings when configured).
- `Enter` reconnects, `x` stops a running Agent or dismisses a `done` Agent from `rui`'s lists (keeping its conversation and worktree).

## Embedded Terminal Controls

The embedded panel starts on the right 40% of the screen. When Ghostty is installed, it reads `ghostty +show-config` on attach for colors and palette.

- `F6` / `Ctrl+\` / `Shift+Esc` / `Alt+h` (or clicking either side): switch focus between `rui` and the Agent panel.
- `Ctrl+]`: open the Agent panel prefix menu (`f` focus, `h` or `Ctrl+]` hide, `z` split/fullscreen, `a` switch Agent, `r` toggle repo Agent, `l` Agent list, `]` send literal `Ctrl+]`, `Esc` cancel). When hidden, `Ctrl+]` reopens the panel with display mode preserved.
- Single-key shortcuts: `Ctrl+6` (split/fullscreen), `Alt+a` (Agent switcher popup), `Alt+r` (toggle repo Agent).
- Scrolling history: `Shift+Scroll`, `Shift+PageUp/PageDown`, `Shift+Home/End` (typing or pasting returns to live output). While Claude has focus, `Esc` and `Ctrl+C` go to Claude.

## Repo Agent (`R` / `Alt+r` / `br` / `bp`) & MCP Tools

Press `R` in the Agent list (or `br`, or `Alt+r` from anywhere outside text input) to toggle the **repo Agent**, a persistent session in the current checkout for repository-wide PR questions and automation.

For one-off instructions without keeping a session alive, press `bp` on the PR list or review screen (uses the configured `[agent]` CLI preset — e.g. `claude --print`, `codex exec`, `agy --print`, `opencode run` — or `[agent].one_shot_command`); full responses are saved to Agent notifications (`H` / `bh`).

While `rui` runs in GitHub mode, it writes its current PR list view to `$XDG_CACHE_HOME/rui/{owner}_{repo}/status.json` and exposes MCP tools over `$XDG_CACHE_HOME/rui/{owner}_{repo}/control.sock` via `rui mcp --repo OWNER/REPO`:

- `list_prs` — live per-PR state (readiness, unresolved threads, unseen changes, mute, section, PR Agent state) plus `fetched_at`
- `set_muted`, `mark_seen`, `move_to_section` — triage PRs
- `list_sections`, `rename_section`, `delete_section`, `move_section` — manage sections
- `refresh` — refetch the PR list
- `open_pr`, `show_file`, `pr_files`, `draft_comment` — inspect PRs and queue pending review comments (nothing reaches GitHub until you submit in `rui`)
- `notify` — one-line status message, terminal bell, OSC 777 desktop notification (needs `set -g allow-passthrough on` under tmux), recorded in `H`

### Event streaming (`rui events`)

For standing rules (e.g., "move PRs whose CI fails to Needs fix"), the repo Agent can watch `rui events --repo OWNER/REPO`, which polls the running `rui` every 5 seconds and prints one JSON line whenever PRs gain unseen changes, enter the list, or leave it (tracking its cursor in `$XDG_CACHE_HOME/rui/{owner}_{repo}/events_cursor.json`).

## Multiplexer Adapter (`[multiplexer]`)

`rui` auto-detects `tmux` and `rex` for worktree splits (`gf`, `gt`, local `ba`) and Agent windows (`bw`). To integrate another multiplexer (Zellij, WezTerm, Kitty, Ghostty, etc.):

```toml
[multiplexer]
command = ["rui-mux"]
when_env = ["ZELLIJ"]                            # optional: activate only when listed env var is non-empty
strip_env = ["ZELLIJ", "ZELLIJ_SESSION_NAME"]    # optional: extra env vars stripped in embedded terminal
program_status = "auto"                          # "auto" (OSC 7501 in Rex), "always", or "never"
```

`rui` invokes the adapter directly (without shell expansion) with:
- `<command...> split [--cwd <dir>] [--title <title>] [-- <program> <args...>]`
- `<command...> window --name <name> --cwd <dir> -- <program> <args...>`

When the hosting terminal sets `OSC7577_TOKEN` (such as Rex's Program Resume Protocol), `rui` automatically reports its resume command and working directory via OSC 7577, strips `OSC7577_TOKEN` from child processes, and sends `clear=1` on user-initiated exit while preserving the record on `SIGTERM`/`SIGHUP`.
