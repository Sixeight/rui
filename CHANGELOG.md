# Changelog

## [v0.0.3](https://github.com/Sixeight/rui/compare/v0.0.2...v0.0.3) - 2027-01-02

- feat(tui): support batch mute/unmute for marked PRs and clear marks by @Sixeight in https://github.com/Sixeight/rui/pull/6
- fix(tui): stabilize and speed up PR history list sorting, icons, and rendering by @Sixeight in https://github.com/Sixeight/rui/pull/9
- fix(tui): retry ETXTBSY when probing mock multiplexer script in test by @Sixeight in https://github.com/Sixeight/rui/pull/10
- feat(tui): prioritize failing and actionable checks in vc popup by @Sixeight in https://github.com/Sixeight/rui/pull/11
- feat(tui): split review header diff stats into impl and test by @Sixeight in https://github.com/Sixeight/rui/pull/12
- chore(deps): resolve Dependabot security alerts by @Sixeight in https://github.com/Sixeight/rui/pull/13
- feat: add PBT, TLA+ runner, Lean 4 proofs, and fix CI lookup by @Sixeight in https://github.com/Sixeight/rui/pull/14
- ci: cache prebuilt libghostty-vt and speed up PR workflow by @Sixeight in https://github.com/Sixeight/rui/pull/15
- chore: add CODEOWNERS to request review from @Sixeight by @Sixeight in https://github.com/Sixeight/rui/pull/17
- feat: allow swapping background agent CLI and backend by @Sixeight in https://github.com/Sixeight/rui/pull/18
- feat(tui): improve diff readability in unified and side-by-side views by @Sixeight in https://github.com/Sixeight/rui/pull/19
- fix(tui): resolve diff view visual glitches in unified and side-by-side views by @Sixeight in https://github.com/Sixeight/rui/pull/20
- feat(tui): expand diff context at cursor position on zx by @Sixeight in https://github.com/Sixeight/rui/pull/21
- feat(tui): allow sorting comments in the Comments popup by @Sixeight in https://github.com/Sixeight/rui/pull/22
- fix(tui): keep scroll position on large markdown tables with images by @Sixeight in https://github.com/Sixeight/rui/pull/23
- chore: trim unused dependencies and features by @Sixeight in https://github.com/Sixeight/rui/pull/24
- refactor: modularize core, tree-sitter, App state, and TUI rendering monoliths by @Sixeight in https://github.com/Sixeight/rui/pull/25
- fix(tui): reverse same-timestamp comment ties and parse updated_at for comment sorting by @Sixeight in https://github.com/Sixeight/rui/pull/26
- chore(build): speed up local, test, and release builds by @Sixeight in https://github.com/Sixeight/rui/pull/27
- feat(tui): send prompts with screen context to running background agents by @Sixeight in https://github.com/Sixeight/rui/pull/28
- chore(deps): upgrade ratatui to 0.30 to resolve lru Dependabot alert by @Sixeight in https://github.com/Sixeight/rui/pull/29
- feat(tui): add side-by-side connector ribbons, moved-edit pairing, and smart lockfile view by @Sixeight in https://github.com/Sixeight/rui/pull/30
- fix(tui): force unit cell width on Kitty image placeholders by @Sixeight in https://github.com/Sixeight/rui/pull/31
- feat(tui): align agent list empty states with PR list style by @Sixeight in https://github.com/Sixeight/rui/pull/32
- fix(tui): stop blanking empty agent list during periodic background refresh by @Sixeight in https://github.com/Sixeight/rui/pull/33
- feat(rex): add native Rex block plugin via rui-rex crate by @Sixeight in https://github.com/Sixeight/rui/pull/34
- feat(tui): render Retina Kitty images and Mermaid diagrams in Rex blocks by @Sixeight in https://github.com/Sixeight/rui/pull/35

## [v0.0.2](https://github.com/Sixeight/rui/compare/v0.0.1...v0.0.2) - 2026-12-10

- docs(release): add install.sh, Homebrew/mise install docs, and tap auto-update by @Sixeight in https://github.com/Sixeight/rui/pull/4

## [v0.0.1](https://github.com/Sixeight/rui/commits/v0.0.1) - 2026-12-10

- ci: add GitHub Actions workflow for fmt, clippy, tests, and MSRV by @Sixeight in https://github.com/Sixeight/rui/pull/1
- chore: prepare v0.0.1 release with tagpr workflow and early-dev README warning by @Sixeight in https://github.com/Sixeight/rui/pull/2
