use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use rui_tui::config::Config;

pub const DEFAULT_CONFIG_TEMPLATE: &str = "\
# rui configuration
# Location: $XDG_CONFIG_HOME/rui/config.toml (default: ~/.config/rui/config.toml)
# Full reference: https://github.com/Sixeight/rui/blob/main/docs/configuration.md

[ui]
# \"unified\" or \"side-by-side\"
diff_mode = \"unified\"
# \"auto\", \"dark\", or \"light\"
# theme = \"auto\"
# \"auto\" (Nerd Font when available, else Unicode), \"nerd\", or \"unicode\"
# icons = \"auto\"
# Milliseconds to wait before showing prefix key candidates (0 = immediate)
# which_key_delay_ms = 400

[ui.list]
# \"all\", \"open\", or \"draft\"
draft = \"all\"
hide_muted = true
# Default \"involved\" shows PRs you authored, reviewed, or were requested on.
# Set to \"all\" to show every open PR in the repository.
owner = \"involved\"
# Labels kept visible even when the label column is full:
# always_show_labels = [\"area/api\", \"size/L\"]

[ui.review]
ignore_whitespace = false
hide_viewed = true
hide_generated = false
hide_resolved_comments = true
# Comments popup sort: \"created\", \"updated\", \"path\", or \"unresolved\"
# comments_sort = \"created\"
# \"asc\" or \"desc\"
# comments_sort_dir = \"asc\"
# \"signal\" folds low-signal noise lines; \"normal\" shows all lines.
density = \"signal\"
# syntax_theme = \"base16-ocean.dark\"

[tools]
# Uncomment to override auto-detected tools ($VISUAL, $EDITOR, vi):
# editor = [\"code\", \"--wait\"]
# markdown_opener = [\"mo\", \"--target\", \"rui\", \"--open\"]

[files]
# Additional glob patterns for test or generated file classification:
# tests = [\"qa/**\", \"*_harness.rs\"]
# auto_generated = [\"*.snap\"]

[snippets]
# Comment templates cycled with Tab in comment / merge popups:
# comment = [\"nit: \", \"question: \"]
# merge = [\"LGTM!\"]

[agent]
# Background agent host backend: \"auto\", \"rex\", \"claude\", \"tmux\", or \"command\"
# backend = \"auto\"
# backend_command = [\"rui-agent-backend\"]
# Agent CLI preset/command (auto-detects claude, codex, antigravity/agy, opencode, or custom):
# preset = \"auto\"
# command = [\"claude\"]
# one_shot_command = [\"codex\", \"exec\", \"{prompt}\"]
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Warning,
    OptionalMissing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckItem {
    pub status: CheckStatus,
    pub label: &'static str,
    pub detail: String,
}

impl CheckItem {
    fn ok(label: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::Ok,
            label,
            detail: detail.into(),
        }
    }

    fn warn(label: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::Warning,
            label,
            detail: detail.into(),
        }
    }

    fn optional(label: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status: CheckStatus::OptionalMissing,
            label,
            detail: detail.into(),
        }
    }
}

pub fn format_doctor_report(items: &[CheckItem]) -> String {
    let mut lines = vec![
        format!("rui {} doctor", env!("CARGO_PKG_VERSION")),
        String::new(),
    ];
    let mut warnings = 0usize;
    for item in items {
        let icon = match item.status {
            CheckStatus::Ok => "✓",
            CheckStatus::Warning => {
                warnings += 1;
                "!"
            }
            CheckStatus::OptionalMissing => "○",
        };
        lines.push(format!("  {icon} {:<18} {}", item.label, item.detail));
    }
    lines.push(String::new());
    if warnings == 0 {
        lines.push("All required checks passed. Run 'rui' or 'rui --local' to start.".to_string());
    } else {
        lines.push(format!(
            "{warnings} check(s) need attention for GitHub mode. ('rui --local' works in any git repo.)"
        ));
    }
    lines.join("\n")
}

pub fn run_doctor() -> Result<()> {
    let items = collect_doctor_checks();
    println!("{}", format_doctor_report(&items));
    Ok(())
}

pub fn run_config_init(force: bool) -> Result<()> {
    let path = Config::config_path();
    let created = write_starter_config(&path, force)?;
    println!("Created {}", created.display());
    Ok(())
}

fn write_starter_config(path: &Path, force: bool) -> Result<PathBuf> {
    if path.exists() && !force {
        bail!(
            "Config already exists at {}. Pass --force to overwrite.",
            path.display()
        );
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create {}", parent.display()))?;
    }
    std::fs::write(path, DEFAULT_CONFIG_TEMPLATE)
        .with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(path.to_path_buf())
}

fn collect_doctor_checks() -> Vec<CheckItem> {
    let mut items = Vec::new();
    items.push(check_repository());
    items.push(check_github_cli());
    let (config, config_item) = check_config(&Config::config_path());
    items.push(config_item);
    items.push(check_editor(&config));
    items.push(check_browser_opener());
    items.push(check_clipboard());
    items.push(check_multiplexer(&config));
    items.push(check_background_agent(&config));
    items
}

fn check_repository() -> CheckItem {
    match rui_core::local::detect_local_repo() {
        Ok(Some(repo)) => CheckItem::ok(
            "Git repository",
            format!("{}/{} ({})", repo.owner, repo.repo, repo.root.display()),
        ),
        Ok(None) => match rui_core::local::detect_local_git_repo() {
            Ok(Some(repo)) => CheckItem::warn(
                "Git repository",
                format!(
                    "{} (no GitHub remote; 'rui --local' is available)",
                    repo.root.display()
                ),
            ),
            _ => CheckItem::warn(
                "Git repository",
                "not inside a git repository (run from a repo or pass a PR URL)",
            ),
        },
        Err(error) => CheckItem::warn("Git repository", format!("failed to inspect: {error:#}")),
    }
}

fn check_github_cli() -> CheckItem {
    let output = Command::new("gh")
        .args(["auth", "token", "--hostname", "github.com"])
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(out)
            if out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty() =>
        {
            CheckItem::ok("GitHub CLI (gh)", "authenticated for github.com")
        }
        Ok(_) => CheckItem::warn("GitHub CLI (gh)", "not authenticated — run 'gh auth login'"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => CheckItem::warn(
            "GitHub CLI (gh)",
            "not found — install https://cli.github.com/ and run 'gh auth login'",
        ),
        Err(error) => CheckItem::warn("GitHub CLI (gh)", format!("failed to run gh: {error}")),
    }
}

fn check_config(path: &Path) -> (Config, CheckItem) {
    let Ok(content) = std::fs::read_to_string(path) else {
        return (
            Config::default(),
            CheckItem::optional(
                "Config",
                format!(
                    "{} (not created; using defaults — run 'rui config init')",
                    path.display()
                ),
            ),
        );
    };
    match Config::parse_with_warnings(&content) {
        Ok((config, warnings)) if warnings.is_empty() => {
            (config, CheckItem::ok("Config", path.display().to_string()))
        }
        Ok((config, warnings)) => (
            config,
            CheckItem::warn(
                "Config",
                format!("{} ({})", path.display(), warnings.join("; ")),
            ),
        ),
        Err(error) => (
            Config::default(),
            CheckItem::warn(
                "Config",
                format!("{} failed to parse: {error}", path.display()),
            ),
        ),
    }
}

fn check_editor(config: &Config) -> CheckItem {
    if !config.tools.editor.is_empty() {
        return CheckItem::ok("Editor", config.tools.editor.join(" "));
    }
    for env_name in ["VISUAL", "EDITOR"] {
        if let Ok(value) = std::env::var(env_name)
            && !value.trim().is_empty()
        {
            return CheckItem::ok("Editor", format!("{value} (from ${env_name})"));
        }
    }
    if command_exists("vi") {
        CheckItem::ok("Editor", "vi (fallback)")
    } else {
        CheckItem::optional("Editor", "none found (set $EDITOR or [tools].editor)")
    }
}

fn check_browser_opener() -> CheckItem {
    for candidate in ["open", "xdg-open"] {
        if command_exists(candidate) {
            return CheckItem::ok("Browser opener", candidate);
        }
    }
    CheckItem::optional("Browser opener", "none found (install open or xdg-open)")
}

fn check_clipboard() -> CheckItem {
    for candidate in ["pbcopy", "wl-copy", "xclip", "xsel"] {
        if command_exists(candidate) {
            return CheckItem::ok("Clipboard", candidate);
        }
    }
    CheckItem::optional(
        "Clipboard",
        "no CLI tool found (OSC 52 fallback used in supported terminals)",
    )
}

fn check_multiplexer(config: &Config) -> CheckItem {
    if !config.multiplexer.command.is_empty() {
        return CheckItem::ok("Multiplexer", config.multiplexer.command.join(" "));
    }
    for candidate in ["tmux", "rex"] {
        if command_exists(candidate) {
            return CheckItem::ok("Multiplexer", candidate);
        }
    }
    CheckItem::optional(
        "Multiplexer",
        "none (optional; embedded Agent panel works without one)",
    )
}

fn check_background_agent(config: &Config) -> CheckItem {
    let spec = rui_core::background_agent::AgentBackendSpec::from(&config.agent);
    let rex_available = rui_core::rex_client::RexEndpoint::is_available_fast();
    let backend_kind = rui_core::background_agent::resolve_backend_spec_kind(&spec, rex_available);

    match backend_kind {
        rui_core::background_agent::AgentBackendKind::Command => {
            if let Some(program) = spec.backend_command.first() {
                if command_exists(program) || Path::new(program).is_file() {
                    CheckItem::ok(
                        "Background Agent",
                        format!("command ({})", spec.backend_command.join(" ")),
                    )
                } else {
                    CheckItem::warn(
                        "Background Agent",
                        format!("backend_command '{program}' not found"),
                    )
                }
            } else {
                CheckItem::warn(
                    "Background Agent",
                    "backend = \"command\" requires [agent].backend_command",
                )
            }
        }
        rui_core::background_agent::AgentBackendKind::Tmux => {
            let Some(cli_name) = spec.cli.program_name() else {
                return CheckItem::warn(
                    "Background Agent",
                    "preset = \"custom\" requires [agent].command",
                );
            };
            let has_tmux = command_exists("tmux");
            let has_cli = command_exists(cli_name) || Path::new(cli_name).is_file();
            match (has_tmux, has_cli) {
                (true, true) => CheckItem::ok("Background Agent", format!("{cli_name} via tmux")),
                (false, _) => CheckItem::optional(
                    "Background Agent",
                    format!("tmux not found (required for {cli_name} with tmux backend)"),
                ),
                (true, false) => CheckItem::optional(
                    "Background Agent",
                    format!("{cli_name} not found (configured for tmux backend)"),
                ),
            }
        }
        rui_core::background_agent::AgentBackendKind::Rex => {
            let Some(cli_name) = spec.cli.program_name() else {
                return CheckItem::warn(
                    "Background Agent",
                    "preset = \"custom\" requires [agent].command",
                );
            };
            if command_exists(cli_name) || Path::new(cli_name).is_file() {
                CheckItem::ok("Background Agent", format!("{cli_name} via rex"))
            } else {
                CheckItem::optional(
                    "Background Agent",
                    format!("{cli_name} not found (configured for rex backend)"),
                )
            }
        }
        rui_core::background_agent::AgentBackendKind::Claude
        | rui_core::background_agent::AgentBackendKind::Auto => {
            if !spec.cli.is_claude() {
                return CheckItem::warn(
                    "Background Agent",
                    format!(
                        "claude backend does not support {} CLI; set backend = \"rex\", \"tmux\", or \"command\"",
                        spec.cli.resolved_preset().label()
                    ),
                );
            }
            let program = spec.cli.program_name().unwrap_or("claude");
            if command_exists(program) || Path::new(program).is_file() {
                CheckItem::ok("Background Agent", program)
            } else {
                CheckItem::optional(
                    "Background Agent",
                    format!(
                        "{program} not found (optional; install Claude Code or configure [agent])"
                    ),
                )
            }
        }
    }
}

fn command_exists(command: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            let candidate = dir.join(command);
            if !candidate.is_file() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::metadata(&candidate)
                    .map(|meta| meta.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
            }
            #[cfg(not(unix))]
            {
                true
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_config_template_parses_cleanly() {
        let parsed = Config::parse(DEFAULT_CONFIG_TEMPLATE)
            .expect("starter config template must remain valid TOML for Config");
        assert_eq!(parsed.ui.diff_mode, "unified");
        assert!(parsed.ui.review.hide_viewed);
    }

    #[test]
    fn write_starter_config_creates_file_and_respects_force() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rui/config.toml");

        let created = write_starter_config(&path, false).unwrap();
        assert_eq!(created, path);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            DEFAULT_CONFIG_TEMPLATE
        );

        let err = write_starter_config(&path, false).unwrap_err();
        assert!(err.to_string().contains("--force"));

        std::fs::write(&path, "# custom\n").unwrap();
        write_starter_config(&path, true).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            DEFAULT_CONFIG_TEMPLATE
        );
    }

    #[test]
    fn check_config_reports_missing_valid_and_malformed_files() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.toml");
        let (_, item) = check_config(&missing);
        assert_eq!(item.status, CheckStatus::OptionalMissing);
        assert!(item.detail.contains("rui config init"));

        let valid = dir.path().join("valid.toml");
        std::fs::write(&valid, DEFAULT_CONFIG_TEMPLATE).unwrap();
        let (_, item) = check_config(&valid);
        assert_eq!(item.status, CheckStatus::Ok);

        let unknown = dir.path().join("unknown.toml");
        std::fs::write(&unknown, "[ui]\ndiff_mod = \"side-by-side\"\n").unwrap();
        let (_, item) = check_config(&unknown);
        assert_eq!(item.status, CheckStatus::Warning);
        assert!(item.detail.contains("ui.diff_mod"));

        let broken = dir.path().join("broken.toml");
        std::fs::write(&broken, "[ui.list]\ndraft = \"bogus\"\n").unwrap();
        let (_, item) = check_config(&broken);
        assert_eq!(item.status, CheckStatus::Warning);
        assert!(item.detail.contains("failed to parse"));
    }

    #[test]
    fn format_doctor_report_summarizes_ok_and_warnings() {
        let ok_report = format_doctor_report(&[
            CheckItem::ok("GitHub CLI (gh)", "authenticated"),
            CheckItem::optional("Background Agent", "claude not found"),
        ]);
        assert!(ok_report.contains("✓ GitHub CLI (gh)"));
        assert!(ok_report.contains("○ Background Agent"));
        assert!(ok_report.contains("All required checks passed"));

        let warn_report = format_doctor_report(&[CheckItem::warn(
            "GitHub CLI (gh)",
            "not authenticated — run 'gh auth login'",
        )]);
        assert!(warn_report.contains("! GitHub CLI (gh)"));
        assert!(warn_report.contains("1 check(s) need attention"));
    }

    #[test]
    fn check_background_agent_reports_command_backend_and_incompatible_claude_cli() {
        let missing_cmd = Config::parse("[agent]\nbackend = \"command\"\n").unwrap();
        let item = check_background_agent(&missing_cmd);
        assert_eq!(item.status, CheckStatus::Warning);
        assert!(item.detail.contains("backend_command"), "{}", item.detail);

        let mismatch =
            Config::parse("[agent]\nbackend = \"claude\"\ncommand = [\"codex\"]\n").unwrap();
        let item = check_background_agent(&mismatch);
        assert_eq!(item.status, CheckStatus::Warning);
        assert!(item.detail.contains("codex"), "{}", item.detail);
    }
}
