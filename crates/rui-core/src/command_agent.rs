use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::agent_cli::{AgentCliConfig, AgentLaunchContext, AgentLaunchKind, RuiMcpServer};
use crate::background_agent::{
    AgentAttachTarget, AgentBackend, AgentCleanup, AgentSession, AgentStatusSnapshot,
    LaunchedAgent, OneShotAgentCommand, agent_identity, agent_pull_request, installed_executable,
    pr_agent_system_prompt_for, repo_agent_identity, repo_agent_mcp_config,
    repo_agent_system_prompt_for, worktree_agent_identity, worktree_agent_system_prompt,
};

#[derive(Debug, Deserialize)]
struct CommandSession {
    identity: String,
    cwd: PathBuf,
    state: String,
    #[serde(default)]
    started_at: u64,
    #[serde(default)]
    in_window: bool,
}

#[derive(Debug, Deserialize)]
struct CommandLaunchResponse {
    identity: Option<String>,
    #[serde(default = "default_created")]
    created: bool,
    initial_prompt_error: Option<String>,
}

fn default_created() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct CommandAttachTarget {
    program: PathBuf,
    #[serde(default)]
    args: Vec<String>,
    cwd: PathBuf,
    session_key: Option<String>,
}

/// External adapter backend configured via `[agent].backend_command`.
///
/// Protocol subcommands:
/// - `<cmd...> sessions` -> JSON array of `{identity, cwd, state, started_at?, in_window?}`
/// - `<cmd...> launch --identity <id> --kind <pr|worktree|repo> --cwd <dir> [...] [-- <agent_argv...>]`
///   -> optional JSON `{identity?, created?, initial_prompt_error?}`
/// - `<cmd...> attach-target --identity <id>` -> JSON `{program, args?, cwd, session_key?}`
/// - `<cmd...> logs --identity <id>` -> recent output text
/// - `<cmd...> send-prompt --identity <id> --prompt <text>` -> exit 0
/// - `<cmd...> stop --identity <id>` -> exit 0
pub struct CommandAgentBackend {
    command: Vec<String>,
    cli: AgentCliConfig,
}

impl CommandAgentBackend {
    pub fn new(command: Vec<String>, cli: AgentCliConfig) -> Self {
        Self { command, cli }
    }

    fn base_command(&self) -> Result<Command> {
        let (program, rest) = self
            .command
            .split_first()
            .filter(|(program, _)| !program.is_empty())
            .context("External agent backend requires [agent].backend_command to be configured")?;
        let mut cmd = Command::new(program);
        cmd.args(rest).stdin(Stdio::null());
        Ok(cmd)
    }

    fn run_subcommand(
        &self,
        subcommand: &str,
        args: &[String],
        env: &[(String, String)],
    ) -> Result<String> {
        let mut cmd = self.base_command()?;
        cmd.arg(subcommand).args(args);
        for (key, value) in env {
            cmd.env(key, value);
        }
        let program = &self.command[0];
        let output = cmd.output().with_context(|| {
            format!("Could not run agent backend command: {program} {subcommand}")
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let detail = if stderr.is_empty() {
                String::from_utf8_lossy(&output.stdout).trim().to_string()
            } else {
                stderr
            };
            if detail.is_empty() {
                bail!(
                    "Agent backend '{program} {subcommand}' exited with {}",
                    output.status
                );
            }
            bail!("Agent backend '{program} {subcommand}': {detail}");
        }
        String::from_utf8(output.stdout).with_context(|| {
            format!("Agent backend '{program} {subcommand}' returned invalid UTF-8")
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_named_agent(
        &self,
        identity: String,
        kind: AgentLaunchKind,
        worktree: &Path,
        system_prompt: &str,
        mcp_server: Option<RuiMcpServer<'_>>,
        initial_prompt: Option<&str>,
        owner: Option<&str>,
        repo: Option<&str>,
        pr_number: Option<u64>,
        branch: Option<&str>,
    ) -> Result<LaunchedAgent> {
        let canonical_worktree = worktree
            .canonicalize()
            .unwrap_or_else(|_| worktree.to_path_buf());
        let cwd_str = canonical_worktree.to_string_lossy().into_owned();
        let prompt = initial_prompt.filter(|p| !p.trim().is_empty());
        let mcp_json = mcp_server
            .map(|mcp| repo_agent_mcp_config(mcp.rui_executable, mcp.owner, mcp.repo).to_string());

        let mut args = vec![
            "--identity".into(),
            identity.clone(),
            "--kind".into(),
            kind.as_str().into(),
            "--cwd".into(),
            cwd_str.clone(),
        ];
        if let Some(branch) = branch {
            args.push("--branch".into());
            args.push(branch.to_string());
        }
        if let Some(owner) = owner {
            args.push("--owner".into());
            args.push(owner.to_string());
        }
        if let Some(repo) = repo {
            args.push("--repo".into());
            args.push(repo.to_string());
        }
        if let Some(number) = pr_number {
            args.push("--pr".into());
            args.push(number.to_string());
        }
        args.push("--system-prompt".into());
        args.push(system_prompt.to_string());
        if let Some(prompt) = prompt {
            args.push("--prompt".into());
            args.push(prompt.to_string());
        }
        if let Some(config) = &mcp_json {
            args.push("--mcp-config".into());
            args.push(config.clone());
        }

        let mut env = vec![
            ("RUI_AGENT_IDENTITY".to_string(), identity.clone()),
            ("RUI_AGENT_KIND".to_string(), kind.as_str().to_string()),
            ("RUI_AGENT_CWD".to_string(), cwd_str),
            (
                "RUI_AGENT_SYSTEM_PROMPT".to_string(),
                system_prompt.to_string(),
            ),
        ];
        if let Some(prompt) = prompt {
            env.push(("RUI_AGENT_PROMPT".to_string(), prompt.to_string()));
        }
        if let Some(config) = mcp_json {
            env.push(("RUI_AGENT_MCP_CONFIG".to_string(), config));
        }
        if let Some(mcp) = mcp_server {
            env.push((
                "RUI_AGENT_RUI_BIN".to_string(),
                mcp.rui_executable.to_string_lossy().into_owned(),
            ));
        }
        if let (Some(owner), Some(repo)) = (owner, repo) {
            env.push(("RUI_AGENT_REPO".to_string(), format!("{owner}/{repo}")));
        }
        if let Some(branch) = branch {
            env.push(("RUI_AGENT_BRANCH".to_string(), branch.to_string()));
        }
        if let Some(number) = pr_number {
            env.push(("RUI_AGENT_PR".to_string(), number.to_string()));
        }

        // Include resolved agent CLI argv when an agent command/preset is available.
        let ctx = AgentLaunchContext {
            identity: &identity,
            kind,
            cwd: &canonical_worktree,
            system_prompt,
            initial_prompt,
            mcp_server,
            owner,
            repo,
            pr_number,
            branch,
        };
        if let Ok(spec) = self.cli.build_interactive_launch(&ctx) {
            args.push("--".into());
            args.push(spec.program.to_string_lossy().into_owned());
            args.extend(spec.args);
        }

        let stdout = self.run_subcommand("launch", &args, &env)?;
        if stdout.trim().is_empty() {
            return Ok(LaunchedAgent {
                identity,
                created: true,
                initial_prompt_error: None,
            });
        }
        let parsed: CommandLaunchResponse = serde_json::from_str(&stdout)
            .context("Agent backend 'launch' returned invalid JSON")?;
        Ok(LaunchedAgent {
            identity: parsed.identity.unwrap_or(identity),
            created: parsed.created,
            initial_prompt_error: parsed.initial_prompt_error,
        })
    }
}

impl AgentBackend for CommandAgentBackend {
    fn sessions(&self) -> Result<Vec<AgentSession>> {
        let stdout = self.run_subcommand("sessions", &[], &[])?;
        let raw: Vec<CommandSession> = if stdout.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&stdout)
                .context("Agent backend 'sessions' returned invalid JSON")?
        };
        let mut result: Vec<AgentSession> = raw
            .into_iter()
            .map(|session| AgentSession {
                identity: session.identity,
                cwd: session.cwd,
                state: session.state,
                started_at: session.started_at,
                in_window: session.in_window,
            })
            .collect();
        result.sort_by(|a, b| a.identity.cmp(&b.identity));
        Ok(result)
    }

    fn agent_statuses(&self) -> Result<HashMap<String, String>> {
        Ok(self
            .sessions()?
            .into_iter()
            .map(|session| (session.identity, session.state))
            .collect())
    }

    fn agent_status_snapshot(&self) -> Result<AgentStatusSnapshot> {
        let sessions = self.sessions()?;
        let mut states = HashMap::with_capacity(sessions.len());
        let mut window_attached = HashSet::new();
        for session in sessions {
            if session.in_window {
                window_attached.insert(session.identity.clone());
            }
            states.insert(session.identity, session.state);
        }
        Ok(AgentStatusSnapshot {
            states,
            window_attached,
            reports_window_attachment: true,
        })
    }

    fn recent_output(&self, identity: &str) -> Result<String> {
        self.run_subcommand("logs", &["--identity".into(), identity.to_string()], &[])
    }

    fn launch_worktree_agent(
        &self,
        worktree: &Path,
        branch: &str,
        initial_prompt: Option<&str>,
    ) -> Result<LaunchedAgent> {
        let worktree = worktree
            .canonicalize()
            .context("Could not resolve agent worktree")?;
        let current_branch = crate::local::current_branch(&worktree)?;
        if current_branch != branch {
            bail!("Worktree branch changed: expected {branch}, found {current_branch}");
        }
        self.launch_named_agent(
            worktree_agent_identity(&worktree),
            AgentLaunchKind::Worktree,
            &worktree,
            &worktree_agent_system_prompt(&worktree, branch),
            None,
            initial_prompt,
            None,
            None,
            None,
            Some(branch),
        )
    }

    fn launch_with_initial_prompt(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        worktree: &Path,
        branch: &str,
        initial_prompt: Option<&str>,
    ) -> Result<LaunchedAgent> {
        self.launch_named_agent(
            agent_identity(owner, repo, number),
            AgentLaunchKind::Pr,
            worktree,
            &pr_agent_system_prompt_for(
                owner,
                repo,
                number,
                worktree,
                branch,
                self.cli.is_claude(),
            ),
            None,
            initial_prompt,
            Some(owner),
            Some(repo),
            Some(number),
            Some(branch),
        )
    }

    fn launch_repo_agent(
        &self,
        owner: &str,
        repo: &str,
        checkout: &Path,
        status: &Path,
    ) -> Result<LaunchedAgent> {
        let rui = installed_executable(
            std::env::current_exe().context("Could not locate the rui executable")?,
        );
        let prompt =
            repo_agent_system_prompt_for(&rui, owner, repo, checkout, status, self.cli.is_claude());
        self.launch_named_agent(
            repo_agent_identity(owner, repo),
            AgentLaunchKind::Repo,
            checkout,
            &prompt,
            Some(RuiMcpServer {
                rui_executable: &rui,
                owner,
                repo,
            }),
            None,
            Some(owner),
            Some(repo),
            None,
            None,
        )
    }

    fn repo_agent_one_shot_command(
        &self,
        owner: &str,
        repo: &str,
        checkout: &Path,
        status: &Path,
        prompt: &str,
    ) -> Result<OneShotAgentCommand> {
        self.cli
            .build_one_shot_command(owner, repo, checkout, status, prompt)
    }

    fn stop_agent(&self, identity: &str) -> Result<()> {
        self.run_subcommand("stop", &["--identity".into(), identity.to_string()], &[])?;
        Ok(())
    }

    fn send_prompt(&self, identity: &str, prompt: &str) -> Result<()> {
        let prompt = prompt.trim_end_matches(['\r', '\n']);
        if prompt.trim().is_empty() {
            bail!("Prompt cannot be empty");
        }
        self.run_subcommand(
            "send-prompt",
            &[
                "--identity".into(),
                identity.to_string(),
                "--prompt".into(),
                prompt.to_string(),
            ],
            &[
                ("RUI_AGENT_IDENTITY".to_string(), identity.to_string()),
                ("RUI_AGENT_PROMPT".to_string(), prompt.to_string()),
            ],
        )?;
        Ok(())
    }

    fn stop_merged_agents(
        &self,
        merged: &HashSet<String>,
        check: &mut dyn FnMut(&str, &str, u64) -> Result<bool>,
    ) -> Result<AgentCleanup> {
        let mut results = Vec::new();
        for session in self.sessions()? {
            let identity = session.identity;
            let Some((owner, repo, number)) = agent_pull_request(&identity) else {
                continue;
            };
            let result = (|| {
                if !merged.contains(&identity) && !check(&owner, &repo, number)? {
                    return Ok(false);
                }
                self.stop_agent(&identity)?;
                Ok(true)
            })();
            results.push((identity, result));
        }
        Ok(results)
    }

    fn attach_target(&self, identity: &str) -> Result<AgentAttachTarget> {
        let stdout = self.run_subcommand(
            "attach-target",
            &["--identity".into(), identity.to_string()],
            &[],
        )?;
        let target: CommandAttachTarget = serde_json::from_str(&stdout)
            .context("Agent backend 'attach-target' returned invalid JSON")?;
        Ok(AgentAttachTarget::Pty {
            program: target.program,
            args: target.args,
            cwd: target.cwd,
            session_key: target.session_key.unwrap_or_else(|| identity.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_cli::AgentCliPreset;
    use std::os::unix::fs::PermissionsExt;

    fn write_executable(path: &Path, script: &str) {
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        loop {
            match Command::new(path).arg("--probe").output() {
                Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::yield_now()
                }
                result => {
                    result.unwrap();
                    return;
                }
            }
        }
    }

    #[test]
    fn command_backend_requires_non_empty_backend_command() {
        let backend = CommandAgentBackend::new(Vec::new(), AgentCliConfig::default());
        let err = backend.sessions().unwrap_err().to_string();
        assert!(err.contains("[agent].backend_command"), "{err}");
    }

    #[test]
    fn command_backend_delegates_full_lifecycle_to_external_adapter() {
        let dir = tempfile::tempdir().unwrap();
        let adapter = dir.path().join("adapter");
        write_executable(
            &adapter,
            r#"#!/bin/sh
root=$(dirname "$0")
if [ "$1" = "--probe" ]; then exit 0; fi
sub="$1"
shift
case "$sub" in
  sessions)
    cat "$root/sessions.json"
    ;;
  launch)
    printf '%s\n' "$@" > "$root/launch-args"
    printf '%s|%s|%s\n' "$RUI_AGENT_IDENTITY" "$RUI_AGENT_KIND" "$RUI_AGENT_REPO" > "$root/launch-env"
    cat "$root/registered.json" > "$root/sessions.json"
    printf '{"created":true}\n'
    ;;
  logs)
    printf '%s\n' "$@" > "$root/logs-args"
    printf 'adapter log output\n'
    ;;
  send-prompt)
    printf '%s\n' "$@" > "$root/send-prompt-args"
    printf '%s|%s\n' "$RUI_AGENT_IDENTITY" "$RUI_AGENT_PROMPT" > "$root/send-prompt-env"
    ;;
  attach-target)
    printf '{"program":"/bin/sh","args":["-c","exec codex"],"cwd":"%s","session_key":"key-1"}\n' "$root"
    ;;
  stop)
    printf '%s\n' "$@" > "$root/stop-args"
    printf '[]\n' > "$root/sessions.json"
    ;;
  *) exit 2 ;;
esac
"#,
        );
        let cwd = dir.path().canonicalize().unwrap();
        let identity = agent_identity("owner", "repo", 9);
        std::fs::write(dir.path().join("sessions.json"), "[]").unwrap();
        std::fs::write(
            dir.path().join("registered.json"),
            serde_json::json!([{
                "identity": identity,
                "cwd": cwd,
                "state": "blocked",
                "started_at": 12345,
                "in_window": true
            }])
            .to_string(),
        )
        .unwrap();

        let backend = CommandAgentBackend::new(
            vec![adapter.to_string_lossy().into_owned()],
            AgentCliConfig {
                preset: AgentCliPreset::Codex,
                command: vec!["codex".into()],
                one_shot_command: Vec::new(),
            },
        );
        assert!(backend.sessions().unwrap().is_empty());

        let launched = backend
            .launch_with_initial_prompt("owner", "repo", 9, &cwd, "fix-bug", Some("check CI"))
            .unwrap();
        assert!(launched.created);
        assert_eq!(launched.identity, identity);

        let args = std::fs::read_to_string(dir.path().join("launch-args")).unwrap();
        assert!(args.contains("--identity\nrui-agent-owner/repo-9\n"));
        assert!(args.contains("--kind\npr\n"));
        assert!(args.contains("--branch\nfix-bug\n"));
        assert!(args.contains("--prompt\ncheck CI\n"));
        assert!(args.contains("\n--\ncodex\n"));

        let env_dump = std::fs::read_to_string(dir.path().join("launch-env")).unwrap();
        assert_eq!(env_dump.trim(), "rui-agent-owner/repo-9|pr|owner/repo");

        let snapshot = backend.agent_status_snapshot().unwrap();
        assert_eq!(snapshot.states[&identity], "blocked");
        assert!(snapshot.reports_window_attachment);
        assert!(snapshot.window_attached.contains(&identity));

        assert_eq!(
            backend.recent_output(&identity).unwrap(),
            "adapter log output\n"
        );
        backend.send_prompt(&identity, "review line 42\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("send-prompt-args")).unwrap(),
            format!("--identity\n{identity}\n--prompt\nreview line 42\n")
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("send-prompt-env")).unwrap(),
            format!("{identity}|review line 42\n")
        );
        assert!(backend.send_prompt(&identity, "   ").is_err());
        assert_eq!(
            backend.attach_target(&identity).unwrap(),
            AgentAttachTarget::Pty {
                program: PathBuf::from("/bin/sh"),
                args: vec!["-c".into(), "exec codex".into()],
                cwd: dir.path().to_path_buf(),
                session_key: "key-1".into(),
            }
        );

        let cleanup = backend
            .stop_merged_agents(&HashSet::from([identity.clone()]), &mut |_, _, _| Ok(true))
            .unwrap();
        assert_eq!(cleanup.len(), 1);
        assert!(*cleanup[0].1.as_ref().unwrap());
        assert!(backend.sessions().unwrap().is_empty());
    }
}
