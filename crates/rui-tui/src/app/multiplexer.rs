use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::config::MultiplexerConfig;

pub(super) const BUILTIN_STRIP_ENV: &[&str] = &[
    "TMUX",
    "TMUX_PANE",
    "REX_SESSION",
    "REX_BLOCK",
    "REX_SERVER",
    "REX_CLIENT",
    "OSC7577_TOKEN",
    "COLUMNS",
    "LINES",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaneRequest<'a> {
    pub cwd: Option<&'a Path>,
    pub title: Option<&'a str>,
    /// Empty means start an interactive shell in `cwd`.
    pub command: &'a [OsString],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WindowRequest<'a> {
    pub name: &'a str,
    pub cwd: &'a Path,
    pub program: &'a Path,
    pub args: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Multiplexer {
    Command(Vec<String>),
    Tmux {
        has_session: bool,
        pane: Option<String>,
    },
    Rex {
        session: String,
        block: Option<String>,
    },
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

fn detect_with_env(
    config: &MultiplexerConfig,
    env: impl Fn(&str) -> Option<String>,
) -> Option<Multiplexer> {
    if !config.command.is_empty() {
        let active = config.when_env.is_empty()
            || config
                .when_env
                .iter()
                .any(|name| non_empty(env(name).as_deref()).is_some());
        if active {
            return Some(Multiplexer::Command(config.command.clone()));
        }
    }

    let has_tmux = non_empty(env("TMUX").as_deref()).is_some();
    let tmux_pane = env("TMUX_PANE").filter(|value| !value.is_empty());
    if has_tmux || tmux_pane.is_some() {
        return Some(Multiplexer::Tmux {
            has_session: has_tmux,
            pane: tmux_pane,
        });
    }

    let block = env("REX_BLOCK").filter(|value| !value.is_empty());
    // Rex accepts a block ID as a session selector, even if its tab moved.
    let session = env("REX_SESSION")
        .filter(|value| !value.is_empty())
        .or_else(|| block.clone())?;
    Some(Multiplexer::Rex { session, block })
}

pub(super) fn resolve_for_split(config: &MultiplexerConfig) -> Option<Multiplexer> {
    detect_with_env(config, |name| std::env::var(name).ok()).filter(Multiplexer::can_split)
}

pub(super) fn resolve_for_window(config: &MultiplexerConfig) -> Option<Multiplexer> {
    detect_with_env(config, |name| std::env::var(name).ok()).filter(Multiplexer::can_open_window)
}

impl Multiplexer {
    fn can_split(&self) -> bool {
        match self {
            Self::Command(_) | Self::Rex { .. } => true,
            Self::Tmux { has_session, .. } => *has_session,
        }
    }

    fn can_open_window(&self) -> bool {
        match self {
            Self::Command(_) | Self::Rex { .. } => true,
            Self::Tmux { pane, .. } => pane.is_some(),
        }
    }

    pub(super) fn split_pane(&self, request: &PaneRequest<'_>) -> Result<()> {
        match self {
            Self::Command(argv) => run_external_command(
                argv,
                "split",
                external_split_args(&argv[1..], request),
                "Could not run multiplexer split command",
            ),
            Self::Tmux { .. } => split_tmux_pane(request),
            Self::Rex { session, block } => split_rex_pane(session, block.as_deref(), request),
        }
    }

    pub(super) fn open_window(&self, request: &WindowRequest<'_>) -> Result<()> {
        match self {
            Self::Command(argv) => run_external_command(
                argv,
                "window",
                external_window_args(&argv[1..], request),
                "Could not run multiplexer window command",
            ),
            Self::Tmux {
                pane: Some(source_pane),
                ..
            } => open_tmux_window(source_pane, request),
            Self::Tmux { pane: None, .. } => {
                bail!("TMUX_PANE is not set for opening a tmux window")
            }
            Self::Rex { session, .. } => open_rex_window(session, request),
        }
    }

    pub(super) fn close_window(&self, name: &str) -> Result<bool> {
        match self {
            Self::Command(_) => {
                bail!("Detaching an Agent window is not supported for custom multiplexer commands")
            }
            Self::Tmux {
                pane: Some(source_pane),
                ..
            } => close_tmux_window(source_pane, name),
            Self::Tmux { pane: None, .. } => {
                bail!("TMUX_PANE is not set for closing a tmux window")
            }
            Self::Rex { session, .. } => close_rex_window(session, name),
        }
    }
}

fn command_error(label: &str, output: &Output) -> anyhow::Error {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !stderr.is_empty() {
        return anyhow::anyhow!("{label}: {stderr}");
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !stdout.is_empty() {
        return anyhow::anyhow!("{label}: {stdout}");
    }
    anyhow::anyhow!("{label} exited with {}", output.status)
}

fn run_external_command(
    argv: &[String],
    subcommand: &str,
    args: Vec<OsString>,
    context: &str,
) -> Result<()> {
    let program = argv
        .first()
        .filter(|value| !value.is_empty())
        .context("Multiplexer command is empty")?;
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("{context}: {program}"))?;
    if !output.status.success() {
        return Err(command_error(&format!("{program} {subcommand}"), &output));
    }
    Ok(())
}

fn external_split_args(base_args: &[String], request: &PaneRequest<'_>) -> Vec<OsString> {
    let mut args: Vec<OsString> = base_args.iter().map(OsString::from).collect();
    args.push(OsString::from("split"));
    if let Some(cwd) = request.cwd {
        args.push(OsString::from("--cwd"));
        args.push(cwd.as_os_str().to_os_string());
    }
    if let Some(title) = request.title.filter(|title| !title.trim().is_empty()) {
        args.push(OsString::from("--title"));
        args.push(OsString::from(title));
    }
    if !request.command.is_empty() {
        args.push(OsString::from("--"));
        args.extend(request.command.iter().cloned());
    }
    args
}

fn external_window_args(base_args: &[String], request: &WindowRequest<'_>) -> Vec<OsString> {
    let mut args: Vec<OsString> = base_args.iter().map(OsString::from).collect();
    args.push(OsString::from("window"));
    args.push(OsString::from("--name"));
    args.push(OsString::from(request.name));
    args.push(OsString::from("--cwd"));
    args.push(request.cwd.as_os_str().to_os_string());
    args.push(OsString::from("--"));
    args.push(request.program.as_os_str().to_os_string());
    args.extend(request.args.iter().map(OsString::from));
    args
}

pub(super) fn shell_single_quote(value: &str) -> String {
    value.replace('\'', "'\\''")
}

pub(super) fn shell_single_quote_command(program: &str, args: &[String]) -> String {
    std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .map(|part| format!("'{}'", shell_single_quote(part)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn tmux_split_window_args(cmd: &str) -> Vec<String> {
    vec![
        "split-window".to_string(),
        "-h".to_string(),
        "-P".to_string(),
        "-F".to_string(),
        "#{pane_id}".to_string(),
        cmd.to_string(),
    ]
}

fn tmux_select_pane_title_args(pane_id: &str, pane_title: &str) -> Vec<String> {
    vec![
        "select-pane".to_string(),
        "-t".to_string(),
        pane_id.to_string(),
        "-T".to_string(),
        pane_title.to_string(),
    ]
}

fn tmux_pane_command(request: &PaneRequest<'_>, default_shell: &str) -> Result<String> {
    let command = if request.command.is_empty() {
        format!("exec '{}'", shell_single_quote(default_shell))
    } else {
        let mut parts = Vec::with_capacity(request.command.len());
        for part in request.command {
            parts.push(
                part.to_str()
                    .context("Command argument is not UTF-8")?
                    .to_string(),
            );
        }
        shell_single_quote_command(&parts[0], &parts[1..])
    };
    if let Some(cwd) = request.cwd {
        let cwd = cwd
            .to_str()
            .context("Working directory path is not UTF-8")?;
        Ok(format!("cd '{}' && {command}", shell_single_quote(cwd)))
    } else {
        Ok(command)
    }
}

fn split_tmux_pane(request: &PaneRequest<'_>) -> Result<()> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    let cmd = tmux_pane_command(request, &shell)?;
    let output = Command::new("tmux")
        .args(tmux_split_window_args(&cmd))
        .output()
        .context("Could not split tmux pane")?;
    if !output.status.success() {
        return Err(command_error("tmux split-window", &output));
    }

    let Some(pane_title) = request.title.filter(|title| !title.trim().is_empty()) else {
        return Ok(());
    };
    let pane_id = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if pane_id.is_empty() {
        return Ok(());
    }
    let _ = Command::new("tmux")
        .args(tmux_select_pane_title_args(&pane_id, pane_title))
        .output();
    Ok(())
}

fn open_tmux_window(source_pane: &str, request: &WindowRequest<'_>) -> Result<()> {
    let output = Command::new("tmux")
        .args(["display-message", "-p", "-t", source_pane, "#{session_id}"])
        .output()
        .context("Could not find the review window's tmux session")?;
    if !output.status.success() {
        return Err(command_error("tmux", &output));
    }
    let destination = String::from_utf8(output.stdout)?.trim().to_string();
    let windows = Command::new("tmux")
        .args([
            "list-panes",
            "-s",
            "-t",
            &destination,
            "-F",
            "#{window_name}\t#{window_id}\t#{pane_dead}",
        ])
        .output()
        .context("Could not list Agent attach windows")?;
    if !windows.status.success() {
        return Err(command_error("tmux", &windows));
    }
    if let Some(window) = String::from_utf8(windows.stdout)?.lines().find_map(|line| {
        let mut fields = line.split('\t');
        let name = fields.next()?;
        let window = fields.next()?;
        let dead = fields.next()?;
        (name == request.name && dead == "0").then_some(window)
    }) {
        let output = Command::new("tmux")
            .args(["select-window", "-t", window])
            .output()
            .context("Could not select tmux Agent attach window")?;
        if !output.status.success() {
            return Err(command_error("tmux select-window", &output));
        }
        return Ok(());
    }
    let command = shell_single_quote_command(
        request
            .program
            .to_str()
            .context("Agent command path is not UTF-8")?,
        request.args,
    );
    let output = Command::new("tmux")
        .args([
            "new-window",
            "-t",
            &format!("{destination}:"),
            "-n",
            request.name,
            "-c",
        ])
        .arg(request.cwd)
        .arg(command)
        .output()
        .context("Could not open Agent attach window")?;
    if !output.status.success() {
        return Err(command_error("tmux new-window", &output));
    }
    Ok(())
}

fn close_tmux_window(source_pane: &str, name: &str) -> Result<bool> {
    let output = Command::new("tmux")
        .args(["display-message", "-p", "-t", source_pane, "#{session_id}"])
        .output()
        .context("Could not find the review window's tmux session")?;
    if !output.status.success() {
        return Err(command_error("tmux", &output));
    }
    let destination = String::from_utf8(output.stdout)?.trim().to_string();
    let windows = Command::new("tmux")
        .args([
            "list-panes",
            "-s",
            "-t",
            &destination,
            "-F",
            "#{window_name}\t#{window_id}\t#{pane_dead}",
        ])
        .output()
        .context("Could not list Agent attach windows")?;
    if !windows.status.success() {
        return Err(command_error("tmux", &windows));
    }
    let Some(window) = String::from_utf8(windows.stdout)?.lines().find_map(|line| {
        let mut fields = line.split('\t');
        let window_name = fields.next()?;
        let window = fields.next()?;
        let dead = fields.next()?;
        (window_name == name && dead == "0").then(|| window.to_string())
    }) else {
        return Ok(false);
    };
    let output = Command::new("tmux")
        .args(["kill-window", "-t", &window])
        .output()
        .context("Could not close tmux Agent attach window")?;
    if !output.status.success() {
        return Err(command_error("tmux kill-window", &output));
    }
    Ok(true)
}

fn rex_program_from(rex_bin_dir: Option<&Path>) -> OsString {
    if let Some(dir) = rex_bin_dir
        && !dir.as_os_str().is_empty()
    {
        let candidate = dir.join("rex");
        if candidate.is_file() {
            return candidate.into_os_string();
        }
    }
    OsString::from("rex")
}

fn rex_program() -> OsString {
    let dir = std::env::var_os("REX_BIN_DIR").map(PathBuf::from);
    rex_program_from(dir.as_deref())
}

fn rex_split_args(session: &str, block: Option<&str>, request: &PaneRequest<'_>) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("split"),
        OsString::from("-s"),
        OsString::from(session),
    ];
    if let Some(block) = non_empty(block) {
        args.push(OsString::from("-b"));
        args.push(OsString::from(block));
    }
    args.push(OsString::from("--split=right"));
    if let Some(cwd) = request.cwd {
        args.push(OsString::from("-c"));
        args.push(cwd.as_os_str().to_os_string());
    }
    if let Some(label) = request.title.filter(|title| !title.trim().is_empty()) {
        args.push(OsString::from("--label"));
        args.push(OsString::from(label));
    }
    if !request.command.is_empty() {
        args.push(OsString::from("--"));
        args.extend(request.command.iter().cloned());
    }
    args
}

fn split_rex_pane(session: &str, block: Option<&str>, request: &PaneRequest<'_>) -> Result<()> {
    let output = Command::new(rex_program())
        .args(rex_split_args(session, block, request))
        .output()
        .context("Could not split Rex pane")?;
    if !output.status.success() {
        return Err(command_error("rex split", &output));
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct RexWindowList {
    #[serde(default)]
    windows: Option<Vec<RexWindow>>,
}

#[derive(serde::Deserialize)]
struct RexWindow {
    window_id: String,
    #[serde(default)]
    label: String,
}

fn rex_window_ls_args(session: &str) -> Vec<OsString> {
    vec![
        OsString::from("window"),
        OsString::from("ls"),
        OsString::from("-s"),
        OsString::from(session),
        OsString::from("--json"),
    ]
}

fn rex_window_focus_args(session: &str, window_id: &str) -> Vec<OsString> {
    vec![
        OsString::from("window"),
        OsString::from("focus"),
        OsString::from("-s"),
        OsString::from(session),
        OsString::from(window_id),
    ]
}

fn rex_window_close_args(session: &str, window_id: &str) -> Vec<OsString> {
    vec![
        OsString::from("window"),
        OsString::from("close"),
        OsString::from("-s"),
        OsString::from(session),
        OsString::from(window_id),
    ]
}

fn rex_window_new_args(session: &str, request: &WindowRequest<'_>) -> Vec<OsString> {
    let mut command = vec![
        OsString::from("window"),
        OsString::from("new"),
        OsString::from("-s"),
        OsString::from(session),
        OsString::from("-c"),
        request.cwd.as_os_str().to_os_string(),
        OsString::from(request.name),
        OsString::from("--"),
        request.program.as_os_str().to_os_string(),
    ];
    command.extend(request.args.iter().map(OsString::from));
    command
}

fn find_rex_window_id(stdout: &[u8], window_name: &str) -> Result<Option<String>> {
    let list: RexWindowList =
        serde_json::from_slice(stdout).context("Could not parse Rex window list")?;
    Ok(list
        .windows
        .unwrap_or_default()
        .into_iter()
        .find(|window| window.label == window_name)
        .map(|window| window.window_id))
}

fn open_rex_window(rex_session: &str, request: &WindowRequest<'_>) -> Result<()> {
    let rex = rex_program();
    let windows = Command::new(&rex)
        .args(rex_window_ls_args(rex_session))
        .output()
        .context("Could not list Rex Agent attach windows")?;
    if !windows.status.success() {
        return Err(command_error("rex window ls", &windows));
    }
    if let Some(window_id) = find_rex_window_id(&windows.stdout, request.name)? {
        let output = Command::new(&rex)
            .args(rex_window_focus_args(rex_session, &window_id))
            .output()
            .context("Could not focus Rex Agent attach window")?;
        if !output.status.success() {
            return Err(command_error("rex window focus", &output));
        }
        return Ok(());
    }
    let output = Command::new(&rex)
        .args(rex_window_new_args(rex_session, request))
        .output()
        .context("Could not open Rex Agent attach window")?;
    if !output.status.success() {
        return Err(command_error("rex window new", &output));
    }
    Ok(())
}

fn close_rex_window(rex_session: &str, name: &str) -> Result<bool> {
    let rex = rex_program();
    let windows = Command::new(&rex)
        .args(rex_window_ls_args(rex_session))
        .output()
        .context("Could not list Rex Agent attach windows")?;
    if !windows.status.success() {
        return Err(command_error("rex window ls", &windows));
    }
    let Some(window_id) = find_rex_window_id(&windows.stdout, name)? else {
        return Ok(false);
    };
    let output = Command::new(&rex)
        .args(rex_window_close_args(rex_session, &window_id))
        .output()
        .context("Could not close Rex Agent attach window")?;
    if !output.status.success() {
        return Err(command_error("rex window close", &output));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_from<'a>(pairs: &[(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        move |name| map.get(name).map(|value| (*value).to_string())
    }

    #[test]
    fn shell_single_quote_command_quotes_program_and_args() {
        let command =
            shell_single_quote_command("code", &["--wait".to_string(), "foo'bar".to_string()]);
        assert_eq!(command, "'code' '--wait' 'foo'\\''bar'");
    }

    #[test]
    fn tmux_command_args_match_expected_shape() {
        assert_eq!(
            tmux_split_window_args("cd '/tmp/worktree' && claude"),
            vec![
                "split-window".to_string(),
                "-h".to_string(),
                "-P".to_string(),
                "-F".to_string(),
                "#{pane_id}".to_string(),
                "cd '/tmp/worktree' && claude".to_string(),
            ]
        );

        assert_eq!(
            tmux_select_pane_title_args("%42", "feature/o'hare"),
            vec![
                "select-pane".to_string(),
                "-t".to_string(),
                "%42".to_string(),
                "-T".to_string(),
                "feature/o'hare".to_string(),
            ]
        );
    }

    #[test]
    fn tmux_pane_command_formats_command_and_shell_requests() {
        let cmd = [OsString::from("claude"), OsString::from("--resume")];
        assert_eq!(
            tmux_pane_command(
                &PaneRequest {
                    cwd: Some(Path::new("/tmp/worktree")),
                    title: Some("feat"),
                    command: &cmd,
                },
                "/bin/zsh",
            )
            .unwrap(),
            "cd '/tmp/worktree' && 'claude' '--resume'"
        );

        assert_eq!(
            tmux_pane_command(
                &PaneRequest {
                    cwd: Some(Path::new("/tmp/worktree")),
                    title: Some("feat"),
                    command: &[],
                },
                "/bin/zsh",
            )
            .unwrap(),
            "cd '/tmp/worktree' && exec '/bin/zsh'"
        );

        let editor = [
            OsString::from("nvim"),
            OsString::from("+42"),
            OsString::from("/tmp/o'hare.rs"),
        ];
        assert_eq!(
            tmux_pane_command(
                &PaneRequest {
                    cwd: None,
                    title: None,
                    command: &editor,
                },
                "/bin/zsh",
            )
            .unwrap(),
            "'nvim' '+42' '/tmp/o'\\''hare.rs'"
        );
    }

    #[test]
    fn detect_prefers_custom_command_then_tmux_then_rex() {
        let default_cfg = MultiplexerConfig::default();

        let nested = detect_with_env(
            &default_cfg,
            env_from(&[("TMUX", "/tmp/tmux,1,0"), ("REX_SESSION", "session:abc")]),
        )
        .unwrap();
        assert!(nested.can_split());
        assert!(!nested.can_open_window());

        let tmux_pane_only = detect_with_env(
            &default_cfg,
            env_from(&[("TMUX_PANE", "%1"), ("REX_SESSION", "session:abc")]),
        )
        .unwrap();
        assert!(!tmux_pane_only.can_split());
        assert!(tmux_pane_only.can_open_window());

        let rex = detect_with_env(
            &default_cfg,
            env_from(&[("REX_SESSION", "session:abc"), ("REX_BLOCK", "block:def")]),
        )
        .unwrap();
        assert_eq!(
            rex,
            Multiplexer::Rex {
                session: "session:abc".to_string(),
                block: Some("block:def".to_string()),
            }
        );
        assert!(rex.can_split());
        assert!(rex.can_open_window());

        assert_eq!(
            detect_with_env(&default_cfg, env_from(&[("TMUX", ""), ("REX_SESSION", "")])),
            None
        );

        let custom = MultiplexerConfig {
            command: vec!["rui-mux".to_string()],
            when_env: Vec::new(),
            strip_env: Vec::new(),
            ..Default::default()
        };
        assert_eq!(
            detect_with_env(&custom, env_from(&[("TMUX", "/tmp/tmux,1,0")])),
            Some(Multiplexer::Command(vec!["rui-mux".to_string()]))
        );
    }

    #[test]
    fn detect_rex_from_block_without_session() {
        for session in [None, Some("")] {
            let rex = detect_with_env(&MultiplexerConfig::default(), |name| match name {
                "REX_BLOCK" => Some("block:def".to_string()),
                "REX_SESSION" => session.map(str::to_string),
                _ => None,
            })
            .expect("REX_BLOCK identifies a Rex pane and its session");

            assert_eq!(
                rex,
                Multiplexer::Rex {
                    session: "block:def".to_string(),
                    block: Some("block:def".to_string()),
                }
            );
            assert!(rex.can_split());
            assert!(rex.can_open_window());
        }
    }

    #[test]
    fn detect_respects_when_env_gate_before_falling_back() {
        let gated = MultiplexerConfig {
            command: vec!["rui-mux-wezterm".to_string()],
            when_env: vec!["WEZTERM_PANE".to_string()],
            strip_env: Vec::new(),
            ..Default::default()
        };

        assert_eq!(
            detect_with_env(
                &gated,
                env_from(&[("WEZTERM_PANE", "3"), ("TMUX", "/tmp/tmux,1,0")]),
            ),
            Some(Multiplexer::Command(vec!["rui-mux-wezterm".to_string()]))
        );

        assert_eq!(
            detect_with_env(
                &gated,
                env_from(&[("WEZTERM_PANE", ""), ("REX_SESSION", "session:abc")]),
            ),
            Some(Multiplexer::Rex {
                session: "session:abc".to_string(),
                block: None,
            })
        );

        assert_eq!(detect_with_env(&gated, env_from(&[])), None);
    }

    #[test]
    fn external_command_args_follow_split_and_window_protocol() {
        let cmd = [
            OsString::from("claude"),
            OsString::from("--resume"),
            OsString::from("feature/o'hare"),
        ];
        assert_eq!(
            external_split_args(
                &["--profile".to_string(), "dev".to_string()],
                &PaneRequest {
                    cwd: Some(Path::new("/tmp/worktree")),
                    title: Some("feature/o'hare"),
                    command: &cmd,
                },
            ),
            [
                "--profile",
                "dev",
                "split",
                "--cwd",
                "/tmp/worktree",
                "--title",
                "feature/o'hare",
                "--",
                "claude",
                "--resume",
                "feature/o'hare",
            ]
            .map(OsString::from)
            .to_vec()
        );

        assert_eq!(
            external_split_args(
                &[],
                &PaneRequest {
                    cwd: Some(Path::new("/tmp/worktree")),
                    title: Some("   "),
                    command: &[],
                },
            ),
            ["split", "--cwd", "/tmp/worktree"]
                .map(OsString::from)
                .to_vec()
        );

        assert_eq!(
            external_window_args(
                &["--profile".to_string()],
                &WindowRequest {
                    name: "rui-owner/repo-1-abc",
                    cwd: Path::new("/tmp/worktree"),
                    program: Path::new("/usr/local/bin/claude"),
                    args: &["attach".to_string(), "abc".to_string()],
                },
            ),
            [
                "--profile",
                "window",
                "--name",
                "rui-owner/repo-1-abc",
                "--cwd",
                "/tmp/worktree",
                "--",
                "/usr/local/bin/claude",
                "attach",
                "abc",
            ]
            .map(OsString::from)
            .to_vec()
        );
    }

    #[test]
    fn rex_split_args_match_expected_shape() {
        let cmd = [
            OsString::from("claude"),
            OsString::from("--resume"),
            OsString::from("feature/o'hare"),
        ];
        assert_eq!(
            rex_split_args(
                "session:abc",
                Some("block:def"),
                &PaneRequest {
                    cwd: Some(Path::new("/tmp/worktree")),
                    title: Some("feature/o'hare"),
                    command: &cmd,
                },
            ),
            [
                "split",
                "-s",
                "session:abc",
                "-b",
                "block:def",
                "--split=right",
                "-c",
                "/tmp/worktree",
                "--label",
                "feature/o'hare",
                "--",
                "claude",
                "--resume",
                "feature/o'hare",
            ]
            .map(OsString::from)
            .to_vec()
        );

        assert_eq!(
            rex_split_args(
                "session:abc",
                None,
                &PaneRequest {
                    cwd: Some(Path::new("/tmp/worktree")),
                    title: Some("   "),
                    command: &[],
                },
            ),
            [
                "split",
                "-s",
                "session:abc",
                "--split=right",
                "-c",
                "/tmp/worktree",
            ]
            .map(OsString::from)
            .to_vec()
        );
    }

    #[test]
    fn rex_window_command_args_match_expected_shape() {
        assert_eq!(
            rex_window_ls_args("session:abc"),
            ["window", "ls", "-s", "session:abc", "--json"]
                .map(OsString::from)
                .to_vec()
        );
        assert_eq!(
            rex_window_focus_args("session:abc", "window:123"),
            ["window", "focus", "-s", "session:abc", "window:123"]
                .map(OsString::from)
                .to_vec()
        );
        assert_eq!(
            rex_window_close_args("session:abc", "window:123"),
            ["window", "close", "-s", "session:abc", "window:123"]
                .map(OsString::from)
                .to_vec()
        );
        assert_eq!(
            rex_window_new_args(
                "session:abc",
                &WindowRequest {
                    name: "rui-owner/repo-1-abc",
                    cwd: Path::new("/tmp/worktree"),
                    program: Path::new("/usr/local/bin/claude"),
                    args: &["attach".to_string(), "abc".to_string()],
                },
            ),
            [
                "window",
                "new",
                "-s",
                "session:abc",
                "-c",
                "/tmp/worktree",
                "rui-owner/repo-1-abc",
                "--",
                "/usr/local/bin/claude",
                "attach",
                "abc",
            ]
            .map(OsString::from)
            .to_vec()
        );
    }

    #[test]
    fn find_rex_window_id_matches_exact_window_label() {
        let payload = br#"{
            "session_id": "session:abc",
            "windows": [
                {"window_id": "window:111", "label": "Window 111"},
                {"window_id": "window:222", "label": "rui-owner/repo-1-abc"}
            ]
        }"#;
        assert_eq!(
            find_rex_window_id(payload, "rui-owner/repo-1-abc").unwrap(),
            Some("window:222".to_string())
        );
        assert_eq!(
            find_rex_window_id(payload, "RUI-OWNER/REPO-1-ABC").unwrap(),
            None
        );
        assert_eq!(
            find_rex_window_id(br#"{"windows": null}"#, "rui-owner/repo-1-abc").unwrap(),
            None
        );
        assert_eq!(
            find_rex_window_id(br#"{"windows": []}"#, "rui-owner/repo-1-abc").unwrap(),
            None
        );
        assert!(find_rex_window_id(b"not json", "rui-owner/repo-1-abc").is_err());
    }

    #[test]
    fn rex_program_uses_rex_bin_dir_when_binary_exists() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(rex_program_from(None), OsString::from("rex"));
        assert_eq!(rex_program_from(Some(dir.path())), OsString::from("rex"));

        let bin = dir.path().join("rex");
        std::fs::write(&bin, b"").unwrap();
        assert_eq!(rex_program_from(Some(dir.path())), bin.into_os_string());
    }

    /// Write a script and return once it can be executed. A child that
    /// another test thread forks while the script is open for writing
    /// inherits that descriptor, and exec fails with ETXTBSY until it execs.
    #[cfg(unix)]
    fn write_executable(path: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;

        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        loop {
            match Command::new(path).arg("--probe").output() {
                Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::yield_now();
                }
                result => {
                    let output = result.unwrap();
                    assert!(
                        output.status.success(),
                        "probe failed: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    return;
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn custom_multiplexer_command_runs_split_window_and_surfaces_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("invocations.log");
        let script = dir.path().join("mock-mux");
        write_executable(
            &script,
            &format!(
                "#!/bin/sh\n\
                 if [ \"$1\" = \"--probe\" ]; then\n\
                     exit 0\n\
                 fi\n\
                 if [ \"$1\" = \"--fail\" ]; then\n\
                     echo 'mux unavailable' >&2\n\
                     exit 1\n\
                 fi\n\
                 printf '%s\\n' \"$@\" > '{}'\n",
                shell_single_quote(&log.display().to_string()),
            ),
        );

        let mux = Multiplexer::Command(vec![script.display().to_string()]);
        let cmd = [OsString::from("claude"), OsString::from("--resume")];
        mux.split_pane(&PaneRequest {
            cwd: Some(Path::new("/tmp/work tree")),
            title: Some("feat/o'hare"),
            command: &cmd,
        })
        .unwrap();
        let recorded = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            recorded.lines().collect::<Vec<_>>(),
            vec![
                "split",
                "--cwd",
                "/tmp/work tree",
                "--title",
                "feat/o'hare",
                "--",
                "claude",
                "--resume",
            ]
        );

        mux.open_window(&WindowRequest {
            name: "rui-owner/repo-1-abc",
            cwd: Path::new("/tmp/work tree"),
            program: Path::new("/usr/bin/claude"),
            args: &["attach".to_string(), "abc".to_string()],
        })
        .unwrap();
        let recorded = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            recorded.lines().collect::<Vec<_>>(),
            vec![
                "window",
                "--name",
                "rui-owner/repo-1-abc",
                "--cwd",
                "/tmp/work tree",
                "--",
                "/usr/bin/claude",
                "attach",
                "abc",
            ]
        );

        let failing = Multiplexer::Command(vec![script.display().to_string(), "--fail".into()]);
        let err = failing
            .split_pane(&PaneRequest {
                cwd: None,
                title: None,
                command: &[],
            })
            .unwrap_err();
        assert!(err.to_string().contains("mux unavailable"), "{err:#}");

        let close_err = mux.close_window("rui-owner/repo-1-abc").unwrap_err();
        assert!(
            close_err.to_string().contains("not supported"),
            "{close_err:#}"
        );
    }
}
