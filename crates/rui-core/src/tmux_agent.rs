use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::agent_cli::{AgentCliConfig, AgentLaunchContext, AgentLaunchKind, RuiMcpServer};
use crate::background_agent::{
    AGENT_PREFIX, AgentAttachTarget, AgentBackend, AgentCleanup, AgentSession, LaunchedAgent,
    OneShotAgentCommand, REPO_AGENT_PREFIX, agent_identity, agent_pull_request,
    installed_executable, pr_agent_system_prompt_for, repo_agent_identity,
    repo_agent_system_prompt_for, worktree_agent_identity, worktree_agent_system_prompt,
};

const DEFAULT_TMUX_SOCKET: &str = "rui-agents";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct TmuxAgentMeta {
    identity: String,
    cwd: PathBuf,
    started_at: u64,
}

#[derive(Clone, Debug)]
struct DiscoveredTmuxSession {
    tmux_name: String,
    identity: String,
    cwd: PathBuf,
    state: String,
    dead: bool,
    started_at: u64,
}

/// Persistent background agent backend hosted on a dedicated tmux server socket,
/// allowing any agent CLI (Claude, Codex, Antigravity, OpenCode, or custom) to run in
/// the background without requiring Rex or Claude's native `--bg` support.
pub struct TmuxAgentBackend {
    tmux_program: PathBuf,
    socket_name: String,
    cli: AgentCliConfig,
    state_dir: PathBuf,
}

impl Default for TmuxAgentBackend {
    fn default() -> Self {
        Self::with_cli(AgentCliConfig::default())
    }
}

impl TmuxAgentBackend {
    pub fn with_cli(cli: AgentCliConfig) -> Self {
        Self {
            tmux_program: PathBuf::from("tmux"),
            socket_name: DEFAULT_TMUX_SOCKET.to_string(),
            cli,
            state_dir: crate::paths::cache_dir().unwrap_or_else(|| PathBuf::from(".cache/rui")),
        }
    }

    fn tmux_command(&self) -> Command {
        let mut command = Command::new(&self.tmux_program);
        command
            .args(["-L", &self.socket_name])
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .stdin(Stdio::null());
        command
    }

    fn run_tmux(&self, command: &mut Command, context: &str) -> Result<Output> {
        match command.output() {
            Ok(output) => Ok(output),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => bail!(
                "tmux is not installed. Install tmux or choose another [agent].backend (rex, claude, command)."
            ),
            Err(error) => Err(error).context(context.to_string()),
        }
    }

    fn lock_path(&self) -> PathBuf {
        self.state_dir.join("tmux-agents.lock")
    }

    fn meta_path(&self) -> PathBuf {
        self.state_dir.join("tmux-agents.json")
    }

    fn lock_state(&self) -> Result<std::fs::File> {
        std::fs::create_dir_all(&self.state_dir)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.lock_path())?;
        lock.lock()?;
        Ok(lock)
    }

    fn load_meta(&self) -> HashMap<String, TmuxAgentMeta> {
        std::fs::read(self.meta_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_meta(&self, meta: &HashMap<String, TmuxAgentMeta>) -> Result<()> {
        std::fs::create_dir_all(&self.state_dir)?;
        let path = self.meta_path();
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let result = (|| -> Result<()> {
            std::fs::write(&tmp, serde_json::to_vec(meta)?)?;
            std::fs::rename(&tmp, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result.context("Could not save tmux agent metadata")
    }

    fn discover_sessions(
        &self,
        meta: &HashMap<String, TmuxAgentMeta>,
    ) -> Result<Vec<DiscoveredTmuxSession>> {
        let mut command = self.tmux_command();
        command.args([
            "list-panes",
            "-a",
            "-F",
            "#{session_name}\t#{pane_dead}\t#{pane_dead_status}\t#{pane_current_path}\t#{session_created}\t#{@rui_identity}\t#{@rui_cwd}",
        ]);
        let output = self.run_tmux(&mut command, "Could not list tmux background agents")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if is_tmux_no_server(&stderr) {
                return Ok(Vec::new());
            }
            bail!("tmux: {}", stderr.trim());
        }
        let stdout = String::from_utf8(output.stdout).context("tmux output is not valid UTF-8")?;
        let mut sessions = Vec::new();
        let mut seen = HashSet::new();
        for line in stdout.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() < 5 {
                continue;
            }
            let tmux_name = fields[0];
            if !seen.insert(tmux_name.to_string()) {
                continue;
            }
            let pane_dead = fields[1] == "1";
            let pane_dead_status = fields[2].trim().parse::<i32>().ok();
            let pane_path = fields[3];
            let session_created_secs = fields[4].trim().parse::<u64>().unwrap_or(0);
            let opt_identity = fields.get(5).copied().unwrap_or("").trim();
            let opt_cwd = fields.get(6).copied().unwrap_or("").trim();

            let entry = meta.get(tmux_name);
            let identity = if let Some(entry) = entry {
                entry.identity.clone()
            } else if !opt_identity.is_empty() {
                opt_identity.to_string()
            } else if tmux_name.starts_with(AGENT_PREFIX) {
                tmux_name.to_string()
            } else {
                continue;
            };

            let cwd = entry
                .map(|m| m.cwd.clone())
                .filter(|p| !p.as_os_str().is_empty())
                .or_else(|| (!opt_cwd.is_empty()).then(|| PathBuf::from(opt_cwd)))
                .or_else(|| (!pane_path.is_empty()).then(|| PathBuf::from(pane_path)))
                .unwrap_or_default();

            let started_at = entry
                .map(|m| m.started_at)
                .filter(|&ts| ts > 0)
                .unwrap_or_else(|| session_created_secs.saturating_mul(1_000));

            let state = if pane_dead {
                if pane_dead_status == Some(0) {
                    "done"
                } else {
                    "error"
                }
            } else {
                "working"
            };

            sessions.push(DiscoveredTmuxSession {
                tmux_name: tmux_name.to_string(),
                identity,
                cwd,
                state: state.to_string(),
                dead: pane_dead,
                started_at,
            });
        }
        Ok(sessions)
    }

    fn find_session(
        &self,
        meta: &HashMap<String, TmuxAgentMeta>,
        identity: &str,
    ) -> Result<Option<DiscoveredTmuxSession>> {
        let mut matches: Vec<_> = self
            .discover_sessions(meta)?
            .into_iter()
            .filter(|session| session.identity == identity)
            .collect();
        matches.sort_by_key(|session| (session.state != "done", session.started_at));
        Ok(matches.pop())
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
        let _lock = self.lock_state()?;
        let mut meta = self.load_meta();
        let discovered = self.discover_sessions(&meta)?;

        let mut identity = identity;
        let canonical_worktree = worktree
            .canonicalize()
            .unwrap_or_else(|_| worktree.to_path_buf());

        let mut existing = discovered
            .iter()
            .filter(|session| session.identity == identity)
            .max_by_key(|session| (session.state != "done", session.started_at))
            .cloned();

        if existing.is_none() && identity.starts_with("rui-agent-worktree:") {
            let mut matching_cwd: Vec<_> = discovered
                .iter()
                .filter(|session| {
                    !session.identity.starts_with(REPO_AGENT_PREFIX)
                        && session
                            .cwd
                            .canonicalize()
                            .unwrap_or_else(|_| session.cwd.clone())
                            == canonical_worktree
                })
                .cloned()
                .collect();
            let active_count = matching_cwd
                .iter()
                .filter(|session| session.state != "done")
                .count();
            if active_count > 1 {
                bail!(
                    "Multiple agents are active in this worktree; select one from the Agent list"
                );
            }
            matching_cwd.sort_by_key(|session| (session.state != "done", session.started_at));
            if let Some(session) = matching_cwd.pop() {
                identity = session.identity.clone();
                existing = Some(session);
            }
        }

        if let Some(session) = existing {
            let session_cwd = session
                .cwd
                .canonicalize()
                .unwrap_or_else(|_| session.cwd.clone());
            if !session_cwd.as_os_str().is_empty() && session_cwd != canonical_worktree {
                bail!(
                    "This agent already has a tmux session in another checkout: {}",
                    session.cwd.display()
                );
            }
            return Ok(LaunchedAgent {
                identity,
                created: false,
                initial_prompt_error: initial_prompt
                    .filter(|prompt| !prompt.trim().is_empty())
                    .map(|_| "a session already exists; use ba to enter the instruction".into()),
            });
        }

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
        let launch_spec = self.cli.build_interactive_launch(&ctx)?;
        let argv: Vec<String> = launch_spec
            .argv_with_env()
            .into_iter()
            .map(|arg| if arg == ";" { "\\;".to_string() } else { arg })
            .collect();
        let tmux_name = tmux_session_name(&identity);
        let cwd_str = canonical_worktree.to_string_lossy().into_owned();

        let mut command = self.tmux_command();
        command
            .args(["new-session", "-d", "-s", &tmux_name, "-c", &cwd_str, "--"])
            .args(&argv)
            .args([
                ";",
                "set-option",
                "-t",
                &tmux_name,
                "remain-on-exit",
                "on",
                ";",
                "set-option",
                "-t",
                &tmux_name,
                "@rui_identity",
                &identity,
                ";",
                "set-option",
                "-t",
                &tmux_name,
                "@rui_cwd",
                &cwd_str,
            ]);
        let output = self.run_tmux(&mut command, "Could not start tmux background agent")?;
        if !output.status.success() {
            bail!("tmux: {}", String::from_utf8_lossy(&output.stderr).trim());
        }

        let live_names: HashSet<String> = discovered
            .into_iter()
            .map(|session| session.tmux_name)
            .chain(std::iter::once(tmux_name.clone()))
            .collect();
        meta.retain(|name, _| live_names.contains(name));
        meta.insert(
            tmux_name,
            TmuxAgentMeta {
                identity: identity.clone(),
                cwd: canonical_worktree,
                started_at: now_ms(),
            },
        );
        let _ = self.save_meta(&meta);

        Ok(LaunchedAgent {
            identity,
            created: true,
            initial_prompt_error: None,
        })
    }
}

impl AgentBackend for TmuxAgentBackend {
    fn sessions(&self) -> Result<Vec<AgentSession>> {
        let meta = self.load_meta();
        let mut sessions = self.discover_sessions(&meta)?;
        sessions.sort_by_key(|session| (session.state != "done", session.started_at));
        let mut deduped = HashMap::new();
        for session in sessions {
            deduped.insert(
                session.identity.clone(),
                AgentSession {
                    identity: session.identity,
                    cwd: session.cwd,
                    state: session.state,
                    started_at: session.started_at,
                    in_window: false,
                },
            );
        }
        let mut result: Vec<_> = deduped.into_values().collect();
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

    fn recent_output(&self, identity: &str) -> Result<String> {
        let meta = self.load_meta();
        let session = self
            .find_session(&meta, identity)?
            .context("tmux agent session is no longer available")?;
        let mut command = self.tmux_command();
        command.args([
            "capture-pane",
            "-e",
            "-p",
            "-t",
            &session.tmux_name,
            "-S",
            "-200",
        ]);
        let output = self.run_tmux(&mut command, "Could not capture tmux background output")?;
        if !output.status.success() {
            bail!("tmux: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        String::from_utf8(output.stdout).context("tmux output is not valid UTF-8")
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
        let _lock = self.lock_state()?;
        let mut meta = self.load_meta();
        let sessions: Vec<_> = self
            .discover_sessions(&meta)?
            .into_iter()
            .filter(|session| session.identity == identity)
            .collect();
        if sessions.is_empty() {
            bail!("tmux agent session is no longer available");
        }
        for session in sessions {
            let mut command = self.tmux_command();
            command.args(["kill-session", "-t", &session.tmux_name]);
            let output = self.run_tmux(&mut command, "Could not stop tmux background agent")?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                if !is_tmux_no_server(&stderr) && !stderr.contains("can't find session") {
                    bail!("tmux: {}", stderr.trim());
                }
            }
            meta.remove(&session.tmux_name);
        }
        let _ = self.save_meta(&meta);
        Ok(())
    }

    fn send_prompt(&self, identity: &str, prompt: &str) -> Result<()> {
        let prompt = prompt.trim_end_matches(['\r', '\n']);
        if prompt.trim().is_empty() {
            bail!("Prompt cannot be empty");
        }
        let meta = self.load_meta();
        let session = self
            .find_session(&meta, identity)?
            .context("tmux agent session is no longer available")?;
        if session.dead {
            bail!("tmux agent session has exited");
        }
        let buffer_name = format!("rui-prompt-{}-{}", std::process::id(), now_ms());
        let mut load = Command::new(&self.tmux_program);
        load.args([
            "-L",
            &self.socket_name,
            "load-buffer",
            "-b",
            &buffer_name,
            "-",
        ])
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let mut child = match load.spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => bail!(
                "tmux is not installed. Install tmux or choose another [agent].backend (rex, claude, command)."
            ),
            Err(error) => return Err(error).context("Could not load tmux prompt buffer"),
        };
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(prompt.as_bytes())
                .context("Could not write prompt to tmux buffer")?;
        }
        let load_output = child
            .wait_with_output()
            .context("Could not wait for tmux load-buffer")?;
        if !load_output.status.success() {
            bail!(
                "tmux: {}",
                String::from_utf8_lossy(&load_output.stderr).trim()
            );
        }

        let mut paste = self.tmux_command();
        paste.args([
            "paste-buffer",
            "-p",
            "-d",
            "-b",
            &buffer_name,
            "-t",
            &session.tmux_name,
        ]);
        let paste_output = self.run_tmux(&mut paste, "Could not paste prompt into tmux agent")?;
        if !paste_output.status.success() {
            let mut cleanup = self.tmux_command();
            cleanup.args(["delete-buffer", "-b", &buffer_name]);
            let _ = cleanup.output();
            bail!(
                "tmux: {}",
                String::from_utf8_lossy(&paste_output.stderr).trim()
            );
        }

        let mut enter = self.tmux_command();
        enter.args(["send-keys", "-t", &session.tmux_name, "Enter"]);
        let enter_output = self.run_tmux(&mut enter, "Could not submit prompt to tmux agent")?;
        if !enter_output.status.success() {
            bail!(
                "tmux: {}",
                String::from_utf8_lossy(&enter_output.stderr).trim()
            );
        }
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
        let meta = self.load_meta();
        let session = self
            .find_session(&meta, identity)?
            .context("tmux agent session is no longer available")?;
        Ok(AgentAttachTarget::Pty {
            program: self.tmux_program.clone(),
            args: vec![
                "-L".into(),
                self.socket_name.clone(),
                "attach-session".into(),
                "-t".into(),
                session.tmux_name.clone(),
            ],
            cwd: session.cwd,
            session_key: session.tmux_name,
        })
    }
}

fn is_tmux_no_server(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("no server running")
        || lower.contains("failed to connect to server")
        || lower.contains("error connecting to")
        || lower.contains("no such file or directory")
}

pub(crate) fn tmux_session_name(identity: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in identity.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let sanitized: String = identity
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    format!("{sanitized}-{hash:016x}")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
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

    struct Fixture {
        dir: tempfile::TempDir,
        backend: TmuxAgentBackend,
    }

    impl Fixture {
        fn new(cli: AgentCliConfig) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let program = dir.path().join("tmux");
            write_executable(
                &program,
                r#"#!/bin/sh
root=$(dirname "$0")
if [ "$1" = "--probe" ]; then exit 0; fi
# Strip -L <socket>
if [ "$1" = "-L" ]; then shift 2; fi
case "$1" in
  list-panes)
    if [ ! -f "$root/panes.tsv" ]; then
      echo "no server running on /tmp/tmux-1000/rui-agents" >&2
      exit 1
    fi
    cat "$root/panes.tsv"
    ;;
  new-session)
    printf '%s\n' "$@" > "$root/launch-args"
    cat "$root/registered.tsv" > "$root/panes.tsv"
    ;;
  capture-pane)
    printf '%s\n' "$@" > "$root/capture-args"
    printf 'codex output line\n'
    ;;
  load-buffer)
    printf '%s\n' "$@" > "$root/load-buffer-args"
    cat > "$root/load-buffer-stdin"
    ;;
  paste-buffer)
    printf '%s\n' "$@" > "$root/paste-buffer-args"
    ;;
  send-keys)
    printf '%s\n' "$@" > "$root/send-keys-args"
    ;;
  kill-session)
    printf '%s\n' "$@" > "$root/kill-args"
    rm -f "$root/panes.tsv"
    ;;
  *) exit 2 ;;
esac
"#,
            );
            let backend = TmuxAgentBackend {
                tmux_program: program,
                socket_name: "rui-agents-test".into(),
                cli,
                state_dir: dir.path().join("state"),
            };
            Self { dir, backend }
        }
    }

    #[test]
    fn tmux_session_name_removes_tmux_target_delimiters_and_stays_unique() {
        let a = tmux_session_name("rui-agent-owner/repo.name:1-42");
        let b = tmux_session_name("rui-agent-owner/repo.name:1-43");
        assert_ne!(a, b);
        assert!(!a.contains(':'));
        assert!(!a.contains('.'));
        assert!(!a.contains('/'));
    }

    #[test]
    fn tmux_backend_returns_empty_sessions_when_no_server_is_running() {
        let fixture = Fixture::new(AgentCliConfig::default());
        assert!(fixture.backend.sessions().unwrap().is_empty());
        assert!(fixture.backend.agent_statuses().unwrap().is_empty());
    }

    #[test]
    fn tmux_backend_launches_codex_attaches_reads_logs_and_stops() {
        let cli = AgentCliConfig {
            preset: AgentCliPreset::Auto,
            command: vec!["codex".into(), "-m".into(), "my-model".into()],
            one_shot_command: Vec::new(),
        };
        let fixture = Fixture::new(cli);
        let cwd = fixture.dir.path().canonicalize().unwrap();
        let identity = agent_identity("owner", "repo", 5);
        let tmux_name = tmux_session_name(&identity);
        std::fs::write(
            fixture.dir.path().join("registered.tsv"),
            format!(
                "{tmux_name}\t0\t\t{}\t1700000000\t{identity}\t{}\n",
                cwd.display(),
                cwd.display()
            ),
        )
        .unwrap();

        let launched = fixture
            .backend
            .launch_with_initial_prompt("owner", "repo", 5, &cwd, "feat", Some("fix CI"))
            .unwrap();
        assert!(launched.created);
        assert_eq!(launched.identity, identity);

        let args = std::fs::read_to_string(fixture.dir.path().join("launch-args")).unwrap();
        assert!(args.contains("codex\n-m\nmy-model\n-c\ndeveloper_instructions="));
        assert!(!args.contains("SendMessage"));
        assert!(args.contains("\n--\nfix CI\n"));
        assert!(args.contains("remain-on-exit\non\n"));
        assert!(args.contains(&format!("@rui_identity\n{identity}\n")));

        let sessions = fixture.backend.sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].identity, identity);
        assert_eq!(sessions[0].state, "working");

        assert_eq!(
            fixture.backend.recent_output(&identity).unwrap(),
            "codex output line\n"
        );
        assert_eq!(
            fixture.backend.attach_target(&identity).unwrap(),
            AgentAttachTarget::Pty {
                program: fixture.backend.tmux_program.clone(),
                args: vec![
                    "-L".into(),
                    "rui-agents-test".into(),
                    "attach-session".into(),
                    "-t".into(),
                    tmux_name.clone(),
                ],
                cwd: cwd.clone(),
                session_key: tmux_name.clone(),
            }
        );

        // Reuse existing session without relaunching.
        let reused = fixture
            .backend
            .launch_with_initial_prompt("owner", "repo", 5, &cwd, "feat", Some("second"))
            .unwrap();
        assert!(!reused.created);
        assert!(reused.initial_prompt_error.is_some());

        // Send prompt to running session via load-buffer + paste-buffer -p -d + send-keys Enter.
        fixture
            .backend
            .send_prompt(&identity, "line 1\nline 2\n")
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(fixture.dir.path().join("load-buffer-stdin")).unwrap(),
            "line 1\nline 2"
        );
        let paste_args =
            std::fs::read_to_string(fixture.dir.path().join("paste-buffer-args")).unwrap();
        assert!(paste_args.contains("-p\n-d\n"), "{paste_args}");
        assert!(
            paste_args.contains(&format!("-t\n{tmux_name}\n")),
            "{paste_args}"
        );
        let send_keys_args =
            std::fs::read_to_string(fixture.dir.path().join("send-keys-args")).unwrap();
        assert_eq!(
            send_keys_args,
            format!("send-keys\n-t\n{tmux_name}\nEnter\n")
        );

        // Dead pane reports done on exit 0 and error on non-zero exit, and rejects prompts.
        std::fs::write(
            fixture.dir.path().join("panes.tsv"),
            format!(
                "{tmux_name}\t1\t0\t{}\t1700000000\t{identity}\t{}\n",
                cwd.display(),
                cwd.display()
            ),
        )
        .unwrap();
        assert_eq!(fixture.backend.agent_statuses().unwrap()[&identity], "done");
        let dead_err = fixture
            .backend
            .send_prompt(&identity, "after exit")
            .unwrap_err()
            .to_string();
        assert!(dead_err.contains("exited"), "{dead_err}");

        std::fs::write(
            fixture.dir.path().join("panes.tsv"),
            format!(
                "{tmux_name}\t1\t1\t{}\t1700000000\t{identity}\t{}\n",
                cwd.display(),
                cwd.display()
            ),
        )
        .unwrap();
        assert_eq!(
            fixture.backend.agent_statuses().unwrap()[&identity],
            "error"
        );

        fixture.backend.stop_agent(&identity).unwrap();
        assert!(fixture.backend.sessions().unwrap().is_empty());
    }

    #[test]
    fn missing_tmux_binary_reports_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let backend = TmuxAgentBackend {
            tmux_program: dir.path().join("no-such-tmux"),
            socket_name: "rui-agents-test".into(),
            cli: AgentCliConfig::default(),
            state_dir: dir.path().join("state"),
        };
        let err = backend.sessions().unwrap_err().to_string();
        assert!(err.contains("tmux is not installed"), "{err}");
    }
}
