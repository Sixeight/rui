# rui

> [!WARNING]
> `rui` is in early development (`0.0.x`). Keybindings, configuration, CLI flags, and behavior are still likely to change drastically without notice.

A fast, keyboard-first Rust TUI for managing high-volume GitHub pull requests — triage, organize, monitor, review, and ship without leaving your terminal.

![PR list with custom sections, stacked PRs, CI status, and review readiness](docs/images/pr-list.png)

## Why rui?

When teammates and AI coding agents open dozens of pull requests a day, browser tabs stop scaling. `rui` turns your terminal into a fast PR command center:

- **Triage high-volume PRs at a glance**: see merge readiness, CI state, unresolved threads, unseen changes, and review status in one scannable list. Filter by owner, draft, or CI (`f`), mute noisy PRs (`e`), search across titles and sections (`/`), and browse cached merged/closed history (`fh`).
- **Organize & act in bulk**: group related PRs into custom local sections (`S` / `m`) with foldable headers and issue links, navigate and merge stacked PRs together (`g[` / `g]`), and mark multiple PRs with `Space` for batch actions (`a` — merge, ready/draft, labels, rerun CI, move to section).
- **Orchestrate parallel PR Agents (optional)**: launch background Claude Code sessions per PR or worktree (`ba` / `bw`), track working / input-needed / done states directly in the PR list (`Tab` / `bl`), attach inside an embedded Ghostty terminal panel, or automate triage rules via the repo Agent (`br` / `Alt+r` / `bp`), MCP tools (`rui mcp`), and event stream (`rui events`).
- **Decide fast when you open a diff**: cut through noise with signal-density folding (`zs`), moved-code detection (`m` / `gM`), word-level & side-by-side diffs (`fp`), symbol outlines & go-to-definition (`gs` / `gd` / `gr`), lockfile summaries (`Cargo.lock`, `package-lock.json`, `go.sum`), CI log inspection (`vc`), and inline comments / pending reviews (`c` / `R`).
- **Discoverable keyboard UX & local pre-push mode**: consistent prefix families (`f` filter, `g` go/jump, `v` view, `b` agent, `z` fold, `y` copy) with a live `which-key` overlay and searchable `?` command palette — plus `rui --local` to inspect local Git diffs before opening a PR.

<details>
<summary>More screenshots (review diff, side-by-side &amp; which-key)</summary>

#### Review diff with signal-density folding, inline threads &amp; pending comments
![Review diff view with file tree, signal-density folding, inline threads, and pending review comments](docs/images/review.png)

#### Side-by-side diff &amp; live `which-key` overlay
![Side-by-side diff with live which-key overlay](docs/images/which-key.png)

</details>

## Requirements

`rui` runs on macOS and Linux.

Runtime (for prebuilt binaries — neither Rust, Zig, nor Ghostty is required):
- [GitHub CLI](https://cli.github.com/) (`gh`) authenticated for github.com (`gh auth login`) for GitHub mode (GitHub Enterprise Server is not supported)
- A terminal with truecolor support recommended

Building from source additionally requires:
- Rust 1.90 or later
- Zig 0.17.x on `PATH` (or via `ZIG`) to build the embedded `libghostty-vt` terminal engine (linked statically)

Optional tools:
- Browser / clipboard: `open` or `xdg-open`; `pbcopy`, `wl-copy`, `xclip`, or `xsel`
- Multiplexers & editors: `tmux`, `rex`, or a custom `[multiplexer]` adapter; `$VISUAL` / `$EDITOR` / `[tools].editor`
- External Markdown viewer: `[tools].markdown_opener` (such as `mo`)
- Background Agents: `claude` (Claude Code)

## Install

Prebuilt binaries are provided for **macOS (Apple Silicon)** and **Linux (`x86_64` / `aarch64`)**.

### Homebrew (macOS & Linux)

```bash
brew install Sixeight/tap/rui
```

### mise (macOS & Linux)

```bash
mise use -g github:Sixeight/rui
```

### Install script (macOS & Linux)

Downloads the latest prebuilt binary from [GitHub Releases](https://github.com/Sixeight/rui/releases), verifies its SHA-256 checksum, and installs it to `~/.local/bin` (override with `RUI_INSTALL_DIR` or pin a version with `RUI_VERSION`):

```bash
curl -fsSL https://raw.githubusercontent.com/Sixeight/rui/main/install.sh | sh
```

### From source

```bash
cargo install --locked --git https://github.com/Sixeight/rui
```

From a local checkout:

```bash
cargo install --locked --path .
```

The first source build downloads the pinned Ghostty source and Zig package dependencies for `libghostty-vt`.

## Quick Start

```bash
# 1. Verify git remote, gh auth, config, and optional tools
rui doctor

# 2. (Optional) Create a commented starter ~/.config/rui/config.toml
rui config init

# 3. Open the PR list for the current repository
rui

# Or inspect local git changes before opening a PR
rui --local

# Or jump directly to a specific PR (works outside a git repo too)
rui https://github.com/owner/repo/pull/123

# Or list pull requests across every repository of an organization
# (works outside a git repo; open one with `repo#123` or a PR URL)
rui --org acme
```

### Requests from agents

Agents can hand a PR to you instead of saying so in chat. Each request lands in the **Requests** section at the top of every running rui, with who asked and why under the selected PR. It disappears when the PR is merged or closed, or when you pick **Clear request** from `a`.

```bash
rui request add https://github.com/acme/api/pull/7 --kind merge --from commander \
  --note "Staging is applied; merge, then the deploy runs"
rui request list            # or --json
rui request done acme/api#7
```

With `--org`, the list, filters, mutes, sections, and the MCP server (`rui mcp --repo acme/@org`) cover every repository of the owner. Local checkouts and PR Agents still need `rui` started inside that PR's repository.

### 30-second cheat sheet

| Key | What it does |
|-----|--------------|
| `j` / `k`, `Enter` | Move selection and open a PR, section, or file diff |
| `Space` / `a` | Mark PRs for batch actions / open contextual actions menu (merge, labels, draft, rerun CI, sections) |
| `S` / `m` | Manage custom PR sections / move a PR into a section (or `Later`) |
| `e` | Mute PR (list), mark file viewed & advance (diff/files), or resolve thread (comment) |
| `Tab` / `ba` | Switch between PRs and background Agents / launch or attach a PR Agent |
| `c` / `r` / `R` / `A` | Comment, reply, start/submit a pending review (`--local`: copy comments), or approve PR |
| `f` / `g` / `v` / `b` / `z` / `y` | Open live `which-key` menus for **Filter**, **Go/Jump**, **View**, **Agent**, **Fold**, and **Copy** |
| `?` | Open searchable help & command palette (`Enter` executes the selected command) |

> **Tip:** By default, the PR list filters to PRs you are involved in (`owner = "involved"`). Press `fo` to view all open PRs, or `fh` to browse your merged/closed PR history.

## Keyboard Model

Commands are grouped into consistent families across the PR List and Review screens.

### Navigation (vim-style)

| Keys | Action |
|------|--------|
| `j` / `k` | Move |
| `h` / `l` / `Enter` | Back / open |
| `gg` / `G`, `Home` / `End` | Top / bottom |
| `Ctrl-d/u`, `Ctrl-f/b`, `PgDn` / `PgUp` | Half / full page scroll |
| `/` and `n` / `N` | Search PRs, files, or open diff (`n`/`N` continue across files) |
| `Tab` / `S-Tab` | Next / previous file (in diff), or toggle PRs / Agents (in list) |
| `q` | Back (or quit from PR list / `--local`) |
| `Q` / `Ctrl-c` | Quit from anywhere (`Ctrl-c` asks first when pending comments would be lost) |

### Prefix chords

Press any prefix to open the `which-key` overlay showing live state and available keys:

| Prefix | Family | Examples |
|--------|--------|----------|
| `f` | Filter / visibility | `ff` file list layout, `fp` unified/split, `fb` local diff base, `fv` hide viewed, `fg` hide generated, `fw` ignore whitespace, `fo` owner, `fh` PR history |
| `g` | Go / jump / launch | `gd` definition, `gr` references, `gs` symbol outline, `gf` editor, `gt` terminal, `gn`/`gp` clusters |
| `v` | View | `vi` overview, `vc` CI checks, `vt` comments, `vl` commits, `vm` Markdown source/preview |
| `b` | Agent | `ba` PR Agent, `bw` Agent window, `bl` Agent list, `br` repo Agent, `bp` one-shot repo Agent, `bh` notifications, `bs` summarize description |
| `z` | Fold / density | `zf`/`zM`/`zR` fold section/dir, `zz`/`zt`/`zb` align, `zx`/`zX` expand/collapse context, `zs` signal density, `zi` zoom image |
| `y` | Copy | `yy` ref/path, `yn` PR number, `yu` URL, `yb` branch, `yg` permalink |

### Shared & screen-specific actions

| Keys | List | Review |
|------|------|--------|
| `a` | PR / section actions menu | PR actions menu |
| `d` / `e` | Toggle draft / mute PR | Toggle draft / mark file viewed or resolve thread |
| `o` / `O` | Open in browser / open PR by URL or number | Open PR or links in browser (`o`) |
| `Space` | Mark PRs for batch actions | Select line range for multi-line comment |
| `c` / `r` | — | New comment / reply to comment |
| `R` / `A` | — | Start or submit review / Approve PR |
| `Enter` / `Backspace` | Open PR or fold section | Edit pending comment, toggle `<details>`, zoom image / delete pending comment |
| `S` / `s` | `S`: Manage PR sections | `s`: Toggle file list sidebar |
| `m` / `M` | `m`: Move PR to/from section | `m`: Jump to moved code / `M`: Minimize comment |
| `Ctrl-r` | Refresh | Refresh |
| `E` / `L` / `H` | Error log / background task log / Agent notification history | Error log / background task log / Agent notification history |

In Conversation and Markdown preview, place the cursor on a `<details>` summary and press `Enter` to toggle it (`vm` toggles raw Markdown source). In Comments (`t` / `vt`), press `Tab` or `l` to focus the detail pane.

## Documentation

- **[Configuration, PR Sections, History, Observability & Privacy](docs/configuration.md)** — Full `config.toml` reference (`[ui]`, `[files]`, `[review]`, `[tools]`, `[snippets]`, `[refresh]`), PR sections, cached PR history, OpenTelemetry export, and network/privacy details.
- **[Background Agents & Multiplexer Integrations](docs/agents.md)** — Optional PR & worktree background Agents (`ba` / `bw` / `bl`), repo Agent (`br` / `Alt+r` / `bp`), MCP tools (`rui mcp`), event streaming (`rui events`), embedded Ghostty terminal shortcuts, and `[multiplexer]` / Rex / `waku` integration.

## Additional Features

- Quint (`.qnt`) and TLA+ (`.tla`) syntax highlighting and language filtering, including `quint` / `qnt` and `tla` / `tlaplus` / `tla+` Markdown code fences
- Comments (`t` / `vt`): `z` toggles resolved/outdated threads and minimized comments, sharing the `fr` filter
- Signal density peeks the first low-signal line (`zs` toggles)

## Development

The workspace separates the CLI, terminal UI, and reusable application logic:

- `rui` (`src/main.rs`) parses arguments, runs `doctor` / `config init` / `mcp` / `events` / `detach`, and starts the TUI runtime.
- `rui-tui` (`crates/rui-tui`) owns terminal input, rendering, popups, and background task scheduling.
- `rui-core` (`crates/rui-core`) owns GitHub and local Git access, diff processing (`diff_analysis`), review drafts, PR mutation reconciliation, worktrees, and background Agent management (no terminal rendering or tree-sitter dependencies).
- `rui-tree-sitter` (`crates/rui-tree-sitter`) provides source scopes and import extraction/resolution (Rust, TypeScript/TSX, JavaScript, Go, Python enabled by default via root Cargo features; custom languages can be registered via `LanguageConfig` — see [crates/rui-tree-sitter/tests/registration.rs](crates/rui-tree-sitter/tests/registration.rs)).

```bash
cargo check -p rui-core
cargo test -p rui-core
cargo test -p rui-core --features telemetry
cargo test --workspace
cargo clippy --workspace
cargo fmt -- --check
cargo install --path .   # after finishing changes
```

See [AGENTS.md](./AGENTS.md) for repository conventions.

## License

MIT — see [LICENSE](./LICENSE). Includes vendored bindings in [third_party/libghostty-rs](./third_party/libghostty-rs) (MIT) for [Ghostty](https://ghostty.org/)'s `libghostty-vt` (MIT).
