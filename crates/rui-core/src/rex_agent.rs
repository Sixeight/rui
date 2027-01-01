use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_cli::{AgentCliConfig, AgentLaunchContext, AgentLaunchKind, RuiMcpServer};
use crate::background_agent::{
    AGENT_PREFIX, AgentAttachTarget, AgentBackend, AgentCleanup, AgentSession, AgentStatusSnapshot,
    LaunchedAgent, OneShotAgentCommand, REPO_AGENT_PREFIX, agent_identity, agent_pull_request,
    installed_executable, pr_agent_system_prompt_for, repo_agent_identity,
    repo_agent_system_prompt_for, worktree_agent_identity, worktree_agent_system_prompt,
};
use crate::rex_client::{RexControlClient, RexEndpoint};

const DEDICATED_SESSION_LABEL: &str = "rui-agents";
const MAX_REX_LABEL_BYTES: usize = 128;
const RECENT_OUTPUT_MAX_BYTES: u64 = 131_072;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RexAgentMeta {
    identity: String,
    cwd: PathBuf,
    started_at: u64,
}

#[derive(Clone, Debug)]
struct DiscoveredBlock {
    session_id: String,
    block_id: String,
    identity: String,
    cwd: PathBuf,
    state: String,
    exited: bool,
    started_at: u64,
    in_window: bool,
}

#[derive(Debug, Deserialize)]
struct SessionEntry {
    session_id: String,
    #[serde(default)]
    label: String,
}

#[derive(Debug, Deserialize)]
struct BlockEntry {
    block_id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    creator_name: String,
    #[serde(default)]
    placement: String,
}

#[derive(Debug, Deserialize)]
struct ProcessResult {
    #[serde(default)]
    last_exit: Option<LastExit>,
    #[serde(default)]
    child: Option<ProcessInfo>,
    #[serde(default)]
    foreground: Option<ProcessInfo>,
}

#[derive(Debug, Deserialize)]
struct LastExit {
    exit_code: i32,
}

#[derive(Debug, Deserialize)]
struct ProcessInfo {
    #[serde(default)]
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProgramStatusResult {
    #[serde(default)]
    records: Vec<ProgramStatusRecord>,
}

#[derive(Debug, Deserialize)]
struct ProgramStatusRecord {
    state: String,
    #[serde(default)]
    updated_at: String,
}

/// Persistent background agent backend hosted in detached Rex terminal blocks,
/// observing agent lifecycle via Rex's OSC 7501 Program Status API.
pub struct RexAgentBackend {
    endpoint: Option<RexEndpoint>,
    cli: AgentCliConfig,
    state_dir: PathBuf,
    target_session_override: Option<String>,
}

impl Default for RexAgentBackend {
    fn default() -> Self {
        Self::with_cli(AgentCliConfig::default())
    }
}

impl RexAgentBackend {
    pub fn with_cli(cli: AgentCliConfig) -> Self {
        Self {
            endpoint: None,
            cli,
            state_dir: crate::paths::cache_dir().unwrap_or_else(|| PathBuf::from(".cache/rui")),
            target_session_override: None,
        }
    }

    pub fn with_endpoint(endpoint: RexEndpoint) -> Self {
        Self {
            endpoint: Some(endpoint),
            ..Self::default()
        }
    }

    fn resolve_endpoint(&self) -> Result<RexEndpoint> {
        if let Some(endpoint) = &self.endpoint {
            return Ok(endpoint.clone());
        }
        RexEndpoint::discover()
            .context("Rex server is not available (set REX_SERVER or start rex server)")
    }

    fn connect_and_attach_all(&self) -> Result<(RexEndpoint, RexControlClient, Vec<SessionEntry>)> {
        let endpoint = self.resolve_endpoint()?;
        let mut client = RexControlClient::connect(&endpoint)?;
        let reply = client.call(
            "session.attach_all",
            Some(json!({"event_scope": "session"})),
        )?;
        let sessions: Vec<SessionEntry> = reply
            .get("sessions")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        Ok((endpoint, client, sessions))
    }

    fn lock_path(&self) -> PathBuf {
        self.state_dir.join("rex-agents.lock")
    }

    fn meta_path(&self) -> PathBuf {
        self.state_dir.join("rex-agents.json")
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

    fn load_meta(&self) -> HashMap<String, RexAgentMeta> {
        std::fs::read(self.meta_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_meta(&self, meta: &HashMap<String, RexAgentMeta>) -> Result<()> {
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
        result.context("Could not save Rex agent metadata")
    }

    fn discover_blocks(
        &self,
        client: &mut RexControlClient,
        sessions: &[SessionEntry],
        meta: &HashMap<String, RexAgentMeta>,
    ) -> Result<Vec<DiscoveredBlock>> {
        let mut found = Vec::new();
        for session in sessions {
            let reply = match client.call(
                "session.list_blocks",
                Some(json!({"session_id": session.session_id})),
            ) {
                Ok(reply) => reply,
                Err(_) => continue,
            };
            let blocks: Vec<BlockEntry> = reply
                .get("blocks")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();

            for block in blocks {
                if !block.creator_name.is_empty()
                    && block.creator_name != "com.superlogical.terminal"
                {
                    continue;
                }
                let block_meta = meta.get(&block.block_id);
                let identity = if let Some(entry) = block_meta {
                    entry.identity.clone()
                } else if block.label.starts_with(AGENT_PREFIX) {
                    block.label.clone()
                } else {
                    continue;
                };

                let process: Option<ProcessResult> = client
                    .block_method(
                        &session.session_id,
                        &block.block_id,
                        "com.superlogical.terminal.process",
                        None,
                    )
                    .ok()
                    .and_then(|v| serde_json::from_value(v).ok());
                let status: Option<ProgramStatusResult> = client
                    .block_method(
                        &session.session_id,
                        &block.block_id,
                        "com.superlogical.terminal.program_status",
                        None,
                    )
                    .ok()
                    .and_then(|v| serde_json::from_value(v).ok());

                let exited = process
                    .as_ref()
                    .and_then(|p| p.last_exit.as_ref())
                    .is_some();
                let state = derive_rex_agent_state(
                    process.as_ref().and_then(|p| p.last_exit.as_ref()),
                    status.as_ref().map(|s| s.records.as_slice()).unwrap_or(&[]),
                );
                let cwd = block_meta
                    .map(|m| m.cwd.clone())
                    .or_else(|| {
                        process.as_ref().and_then(|p| {
                            p.child
                                .as_ref()
                                .and_then(|c| c.cwd.as_deref())
                                .or_else(|| p.foreground.as_ref().and_then(|f| f.cwd.as_deref()))
                                .map(PathBuf::from)
                        })
                    })
                    .unwrap_or_default();
                let started_at = block_meta.map(|m| m.started_at).unwrap_or(0);

                found.push(DiscoveredBlock {
                    session_id: session.session_id.clone(),
                    block_id: block.block_id,
                    identity,
                    cwd,
                    state: state.to_string(),
                    exited,
                    started_at,
                    in_window: block.placement == "placed",
                });
            }
        }
        Ok(found)
    }

    fn resolve_target_session(
        &self,
        client: &mut RexControlClient,
        sessions: &[SessionEntry],
    ) -> Result<String> {
        if let Some(session_id) = &self.target_session_override {
            return Ok(session_id.clone());
        }
        let rex_block = std::env::var("REX_BLOCK").ok();
        let rex_session = std::env::var("REX_SESSION").ok();
        resolve_target_session_from_env(
            client,
            sessions,
            rex_block.as_deref(),
            rex_session.as_deref(),
        )
    }

    fn find_block_by_identity(
        &self,
        client: &mut RexControlClient,
        sessions: &[SessionEntry],
        meta: &HashMap<String, RexAgentMeta>,
        identity: &str,
    ) -> Result<Option<DiscoveredBlock>> {
        let mut matches: Vec<_> = self
            .discover_blocks(client, sessions, meta)?
            .into_iter()
            .filter(|block| block.identity == identity)
            .collect();
        matches.sort_by_key(|block| (block.state != "done", block.started_at));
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
        let (_, mut client, sessions) = self.connect_and_attach_all()?;
        let mut meta = self.load_meta();
        let blocks = self.discover_blocks(&mut client, &sessions, &meta)?;

        let mut identity = identity;
        let canonical_worktree = worktree
            .canonicalize()
            .unwrap_or_else(|_| worktree.to_path_buf());

        let mut existing = blocks
            .iter()
            .filter(|block| block.identity == identity)
            .max_by_key(|block| (block.state != "done", block.started_at))
            .cloned();

        if existing.is_none() && identity.starts_with("rui-agent-worktree:") {
            let mut matching_cwd: Vec<_> = blocks
                .iter()
                .filter(|block| {
                    !block.identity.starts_with(REPO_AGENT_PREFIX)
                        && block
                            .cwd
                            .canonicalize()
                            .unwrap_or_else(|_| block.cwd.clone())
                            == canonical_worktree
                })
                .cloned()
                .collect();
            let active_count = matching_cwd
                .iter()
                .filter(|block| block.state != "done")
                .count();
            if active_count > 1 {
                bail!(
                    "Multiple agents are active in this worktree; select one from the Agent list"
                );
            }
            matching_cwd.sort_by_key(|block| (block.state != "done", block.started_at));
            if let Some(block) = matching_cwd.pop() {
                identity = block.identity.clone();
                existing = Some(block);
            }
        }

        if let Some(block) = existing {
            let block_cwd = block
                .cwd
                .canonicalize()
                .unwrap_or_else(|_| block.cwd.clone());
            if !block_cwd.as_os_str().is_empty() && block_cwd != canonical_worktree {
                bail!(
                    "This agent already has a Rex session in another checkout: {}",
                    block.cwd.display()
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

        let target_session_id = self.resolve_target_session(&mut client, &sessions)?;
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
        let argv = launch_spec.argv_with_env();

        let mut options = json!({
            "cwd": canonical_worktree.to_string_lossy(),
            "command": argv,
            "exit": { "on_completion": false },
        });
        if launch_spec.env.is_empty() && launch_spec.program.is_absolute() {
            options["shell"] = json!("none");
        }

        let label = rex_block_label(&identity);
        let reply = client.call(
            "session.new_block",
            Some(json!({
                "session_id": target_session_id,
                "flavor": "com.superlogical.terminal.shell",
                "label": label,
                "options": options,
            })),
        )?;
        let block_id = reply
            .get("block_id")
            .and_then(Value::as_str)
            .context("Rex session.new_block did not return a block_id")?
            .to_string();

        // Prune stale entries while recording the new block.
        let live_ids: HashSet<String> = blocks
            .into_iter()
            .map(|block| block.block_id)
            .chain(std::iter::once(block_id.clone()))
            .collect();
        meta.retain(|id, _| live_ids.contains(id));
        meta.insert(
            block_id,
            RexAgentMeta {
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

impl AgentBackend for RexAgentBackend {
    fn sessions(&self) -> Result<Vec<AgentSession>> {
        let (_, mut client, sessions) = self.connect_and_attach_all()?;
        let meta = self.load_meta();
        let mut blocks = self.discover_blocks(&mut client, &sessions, &meta)?;
        blocks.sort_by_key(|block| (block.state != "done", block.started_at));
        let mut deduped = HashMap::new();
        for block in blocks {
            deduped.insert(
                block.identity.clone(),
                AgentSession {
                    identity: block.identity,
                    cwd: block.cwd,
                    state: block.state,
                    started_at: block.started_at,
                    in_window: block.in_window,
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
        let (_, mut client, sessions) = self.connect_and_attach_all()?;
        let meta = self.load_meta();
        let block = self
            .find_block_by_identity(&mut client, &sessions, &meta, identity)?
            .context("Rex agent session is no longer available")?;
        let reply = client.block_method(
            &block.session_id,
            &block.block_id,
            "com.superlogical.terminal.format",
            Some(json!({
                "format": "vt",
                "trim": true,
                "max_bytes": RECENT_OUTPUT_MAX_BYTES,
            })),
        )?;
        Ok(reply
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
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
        let (_, mut client, sessions) = self.connect_and_attach_all()?;
        let mut meta = self.load_meta();
        let blocks: Vec<_> = self
            .discover_blocks(&mut client, &sessions, &meta)?
            .into_iter()
            .filter(|block| block.identity == identity)
            .collect();
        if blocks.is_empty() {
            bail!("Rex agent session is no longer available");
        }
        for block in blocks {
            client.call(
                "block.close",
                Some(json!({
                    "session_id": block.session_id,
                    "block_id": block.block_id,
                })),
            )?;
            meta.remove(&block.block_id);
        }
        let _ = self.save_meta(&meta);
        Ok(())
    }

    fn send_prompt(&self, identity: &str, prompt: &str) -> Result<()> {
        let prompt = prompt.trim_end_matches(['\r', '\n']);
        if prompt.trim().is_empty() {
            bail!("Prompt cannot be empty");
        }
        let (_, mut client, sessions) = self.connect_and_attach_all()?;
        let meta = self.load_meta();
        let block = self
            .find_block_by_identity(&mut client, &sessions, &meta, identity)?
            .context("Rex agent session is no longer available")?;
        if block.exited {
            bail!("Rex agent session has exited");
        }
        client.block_method(
            &block.session_id,
            &block.block_id,
            "com.superlogical.terminal.input",
            Some(json!({
                "parts": [
                    { "paste": prompt },
                    { "key": "enter" },
                ]
            })),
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
        let (endpoint, mut client, sessions) = self.connect_and_attach_all()?;
        let meta = self.load_meta();
        let block = self
            .find_block_by_identity(&mut client, &sessions, &meta, identity)?
            .context("Rex agent session is no longer available")?;
        Ok(AgentAttachTarget::RexBlock {
            endpoint,
            session_id: block.session_id,
            block_id: block.block_id,
            cwd: block.cwd,
        })
    }
}

pub fn detach_rex_block(endpoint: &RexEndpoint, session_id: &str, block_id: &str) -> Result<bool> {
    let mut client = RexControlClient::connect(endpoint)?;
    client.call(
        "session.attach_all",
        Some(json!({"event_scope": "session"})),
    )?;
    detach_rex_block_with_client(&mut client, session_id, block_id)
}

fn detach_rex_block_with_client(
    client: &mut RexControlClient,
    session_id: &str,
    block_id: &str,
) -> Result<bool> {
    let described = client.call(
        "session.describe_block",
        Some(json!({
            "session_id": session_id,
            "block_id": block_id,
        })),
    )?;
    let placement = described
        .get("block")
        .and_then(|b| b.get("placement"))
        .and_then(Value::as_str)
        .unwrap_or("detached");
    if placement != "placed" {
        return Ok(false);
    }
    client.call(
        "session.detach_block",
        Some(json!({
            "session_id": session_id,
            "block_id": block_id,
        })),
    )?;
    Ok(true)
}

pub fn detach_current_rex_block(block_override: Option<&str>) -> Result<bool> {
    let endpoint = RexEndpoint::discover()
        .context("Rex server is not available (set REX_SERVER or start rex server)")?;
    let rex_block = block_override
        .map(str::to_string)
        .or_else(|| std::env::var("REX_BLOCK").ok());
    let rex_session = std::env::var("REX_SESSION").ok();
    detach_current_rex_block_with_env(&endpoint, rex_block.as_deref(), rex_session.as_deref())
}

fn detach_current_rex_block_with_env(
    endpoint: &RexEndpoint,
    rex_block: Option<&str>,
    rex_session: Option<&str>,
) -> Result<bool> {
    let block_id = rex_block
        .filter(|value| !value.is_empty())
        .context("REX_BLOCK is not set; run inside a Rex pane or pass --block BLOCK_ID")?;
    let mut client = RexControlClient::connect(endpoint)?;
    let attached = client.call(
        "session.attach_all",
        Some(json!({"event_scope": "session"})),
    )?;
    let sessions: Vec<SessionEntry> = attached
        .get("sessions")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let session_id = resolve_session_for_block(&mut client, block_id)
        .or_else(|| {
            let value = rex_session.filter(|v| !v.is_empty())?;
            sessions
                .iter()
                .find(|s| s.session_id == value || s.label == value)
                .map(|s| s.session_id.clone())
        })
        .with_context(|| format!("Could not resolve Rex session for block {block_id}"))?;
    detach_rex_block_with_client(&mut client, &session_id, block_id)
}

pub fn resolve_session_for_block(client: &mut RexControlClient, block_id: &str) -> Option<String> {
    let reply = client
        .call(
            "target.resolve",
            Some(json!({
                "kinds": ["session"],
                "queries": [block_id],
            })),
        )
        .ok()?;
    let first = reply.get("results")?.as_array()?.first()?;
    if first.get("status").and_then(Value::as_str) != Some("resolved") {
        return None;
    }
    first
        .get("target")?
        .get("session_id")?
        .as_str()
        .map(str::to_string)
}

fn resolve_target_session_from_env(
    client: &mut RexControlClient,
    sessions: &[SessionEntry],
    rex_block: Option<&str>,
    rex_session: Option<&str>,
) -> Result<String> {
    if let Some(block_id) = rex_block.filter(|value| !value.is_empty())
        && let Some(session_id) = resolve_session_for_block(client, block_id)
    {
        return Ok(session_id);
    }
    if let Some(value) = rex_session.filter(|value| !value.is_empty())
        && let Some(session) = sessions
            .iter()
            .find(|s| s.session_id == value || s.label == value)
    {
        return Ok(session.session_id.clone());
    }
    if let Some(existing) = sessions
        .iter()
        .find(|session| session.label == DEDICATED_SESSION_LABEL)
    {
        return Ok(existing.session_id.clone());
    }
    let created = client.call(
        "session.create",
        Some(json!({"label": DEDICATED_SESSION_LABEL})),
    )?;
    created
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .context("Rex session.create did not return a session_id")
}

fn state_priority(state: &str) -> u8 {
    match state {
        "blocked" => 4,
        "error" => 3,
        "working" => 2,
        "done" => 1,
        _ => 0,
    }
}

fn normalize_osc7501_state(state: &str) -> &'static str {
    match state {
        "blocked" => "blocked",
        "error" => "error",
        "working" => "working",
        "done" => "done",
        _ => "idle",
    }
}

fn derive_rex_agent_state(
    last_exit: Option<&LastExit>,
    records: &[ProgramStatusRecord],
) -> &'static str {
    if let Some(exit) = last_exit {
        return if exit.exit_code == 0 { "done" } else { "error" };
    }
    records
        .iter()
        .max_by(|a, b| {
            let pa = state_priority(&a.state);
            let pb = state_priority(&b.state);
            pa.cmp(&pb).then_with(|| a.updated_at.cmp(&b.updated_at))
        })
        .map(|record| normalize_osc7501_state(&record.state))
        .unwrap_or("idle")
}

pub(crate) fn rex_block_label(identity: &str) -> String {
    if identity.len() <= MAX_REX_LABEL_BYTES {
        return identity.to_string();
    }
    let mut hash: u32 = 0x811c_9dc5;
    for byte in identity.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let suffix = format!("-{hash:08x}");
    let max_prefix = MAX_REX_LABEL_BYTES - suffix.len();
    let mut end = max_prefix.min(identity.len());
    while end > 0 && !identity.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", &identity[..end])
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
    use crate::rex_client::{CONTROL_SUBPROTOCOL, websocket_accept_key};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct MockBlock {
        session_id: String,
        block_id: String,
        label: String,
        cwd: PathBuf,
        command: Vec<String>,
        records: Vec<Value>,
        last_exit: Option<Value>,
        output: String,
        placement: String,
    }

    #[derive(Default)]
    struct MockRexState {
        sessions: Vec<(String, String)>,
        blocks: Vec<MockBlock>,
        next_block_num: u64,
        closed: Vec<String>,
        detached: Vec<String>,
        inputs: Vec<(String, Value)>,
    }

    struct MockRexServer {
        endpoint: RexEndpoint,
        state: Arc<Mutex<MockRexState>>,
        _dir: tempfile::TempDir,
        state_dir: PathBuf,
    }

    impl MockRexServer {
        fn start() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let sock = dir.path().join("rex.sock");
            let state_dir = dir.path().join("state");
            let listener = UnixListener::bind(&sock).unwrap();
            let state = Arc::new(Mutex::new(MockRexState {
                sessions: vec![("session:test-1".into(), "work".into())],
                blocks: Vec::new(),
                next_block_num: 1,
                closed: Vec::new(),
                detached: Vec::new(),
                inputs: Vec::new(),
            }));
            let thread_state = Arc::clone(&state);
            std::thread::spawn(move || {
                for incoming in listener.incoming() {
                    let Ok(stream) = incoming else {
                        break;
                    };
                    let conn_state = Arc::clone(&thread_state);
                    std::thread::spawn(move || handle_mock_connection(stream, conn_state));
                }
            });
            Self {
                endpoint: RexEndpoint::Unix(sock),
                state,
                _dir: dir,
                state_dir,
            }
        }

        fn backend(&self) -> RexAgentBackend {
            self.backend_with_cli(AgentCliConfig::claude("/usr/local/bin/claude"))
        }

        fn backend_with_cli(&self, cli: AgentCliConfig) -> RexAgentBackend {
            RexAgentBackend {
                endpoint: Some(self.endpoint.clone()),
                cli,
                state_dir: self.state_dir.clone(),
                target_session_override: Some("session:test-1".into()),
            }
        }
    }

    fn handle_mock_connection(mut stream: UnixStream, state: Arc<Mutex<MockRexState>>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
            return;
        }
        let mut key = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':')
                && k.eq_ignore_ascii_case("sec-websocket-key")
            {
                key = v.trim().to_string();
            }
        }
        let accept = websocket_accept_key(&key);
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\
             Sec-WebSocket-Protocol: {CONTROL_SUBPROTOCOL}\r\n\
             \r\n"
        );
        if stream.write_all(resp.as_bytes()).is_err() {
            return;
        }
        let _ = stream.flush();

        while let Some((opcode, payload)) = read_client_frame(&mut stream) {
            if opcode == 0x8 {
                break;
            }
            if opcode != 0x1 {
                continue;
            }
            let msg: Value = serde_json::from_slice(&payload).unwrap();
            match msg["type"].as_str() {
                Some("hello") => {
                    write_server_text(
                        &mut stream,
                        &json!({
                            "type": "welcome",
                            "protocol": CONTROL_SUBPROTOCOL,
                            "limits": {"max_message_bytes": 1_048_576},
                        }),
                    );
                }
                Some("request") => {
                    let id = msg["id"].as_str().unwrap().to_string();
                    let method = msg["method"].as_str().unwrap();
                    let params = &msg["payload"];
                    let response = dispatch_mock_rpc(&state, method, params);
                    let envelope = match response {
                        Ok(payload) => json!({
                            "type": "response",
                            "id": id,
                            "seq": 0,
                            "payload": payload,
                        }),
                        Err((code, message)) => json!({
                            "type": "response",
                            "id": id,
                            "seq": 0,
                            "error": {"code": code, "message": message, "status": 400},
                        }),
                    };
                    write_server_text(&mut stream, &envelope);
                }
                _ => {}
            }
        }
    }

    fn dispatch_mock_rpc(
        state: &Arc<Mutex<MockRexState>>,
        method: &str,
        params: &Value,
    ) -> std::result::Result<Value, (&'static str, String)> {
        let mut st = state.lock().unwrap();
        match method {
            "session.attach_all" => Ok(json!({
                "sessions": st.sessions.iter().map(|(id, label)| json!({
                    "session_id": id,
                    "label": label,
                })).collect::<Vec<_>>()
            })),
            "session.list_blocks" => {
                let sid = params["session_id"].as_str().unwrap_or("");
                Ok(json!({
                    "blocks": st.blocks.iter().filter(|b| b.session_id == sid).map(|b| json!({
                        "block_id": b.block_id,
                        "label": b.label,
                        "creator_name": "com.superlogical.terminal",
                        "placement": b.placement,
                    })).collect::<Vec<_>>()
                }))
            }
            "session.describe_block" => {
                let sid = params["session_id"].as_str().unwrap_or("");
                let bid = params["block_id"].as_str().unwrap_or("");
                let block = st
                    .blocks
                    .iter()
                    .find(|b| b.session_id == sid && b.block_id == bid)
                    .ok_or(("not_found", "block not found".to_string()))?;
                Ok(json!({
                    "block": {
                        "block_id": block.block_id,
                        "label": block.label,
                        "placement": block.placement,
                    }
                }))
            }
            "session.detach_block" => {
                let sid = params["session_id"].as_str().unwrap_or("");
                let bid = params["block_id"].as_str().unwrap_or("");
                let block = st
                    .blocks
                    .iter_mut()
                    .find(|b| b.session_id == sid && b.block_id == bid)
                    .ok_or(("not_found", "block not found".to_string()))?;
                block.placement = "detached".into();
                st.detached.push(bid.to_string());
                Ok(json!({"revision": 3}))
            }
            "session.new_block" => {
                let sid = params["session_id"].as_str().unwrap().to_string();
                let label = params["label"].as_str().unwrap().to_string();
                let cwd = PathBuf::from(params["options"]["cwd"].as_str().unwrap_or(""));
                let command: Vec<String> = params["options"]["command"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect();
                let num = st.next_block_num;
                st.next_block_num += 1;
                let block_id = format!("block:test-{num}");
                st.blocks.push(MockBlock {
                    session_id: sid,
                    block_id: block_id.clone(),
                    label,
                    cwd,
                    command,
                    records: vec![
                        json!({"state": "working", "updated_at": "2026-11-28T00:00:01Z"}),
                    ],
                    last_exit: None,
                    output: "hello from rex\n".into(),
                    placement: "detached".into(),
                });
                Ok(json!({"block_id": block_id, "revision": 1}))
            }
            "com.superlogical.terminal.process" => {
                let bid = params["block_id"].as_str().unwrap_or("");
                let block = st
                    .blocks
                    .iter()
                    .find(|b| b.block_id == bid)
                    .ok_or(("not_found", "block not found".to_string()))?;
                Ok(json!({
                    "last_exit": block.last_exit,
                    "child": block.last_exit.is_none().then(|| json!({
                        "pid": 1234,
                        "user_id": 1000,
                        "name": "claude",
                        "cwd": block.cwd,
                    })),
                }))
            }
            "com.superlogical.terminal.program_status" => {
                let bid = params["block_id"].as_str().unwrap_or("");
                let block = st
                    .blocks
                    .iter()
                    .find(|b| b.block_id == bid)
                    .ok_or(("not_found", "block not found".to_string()))?;
                Ok(json!({"records": block.records}))
            }
            "com.superlogical.terminal.format" => {
                let bid = params["block_id"].as_str().unwrap_or("");
                let block = st
                    .blocks
                    .iter()
                    .find(|b| b.block_id == bid)
                    .ok_or(("not_found", "block not found".to_string()))?;
                Ok(json!({"content": block.output}))
            }
            "com.superlogical.terminal.input" => {
                let bid = params["block_id"].as_str().unwrap_or("").to_string();
                let _block = st
                    .blocks
                    .iter()
                    .find(|b| b.block_id == bid)
                    .ok_or(("not_found", "block not found".to_string()))?;
                let args = params["args"].clone();
                st.inputs.push((bid, args));
                Ok(json!({"bytes_written": 16}))
            }
            "block.close" => {
                let bid = params["block_id"].as_str().unwrap_or("").to_string();
                st.blocks.retain(|b| b.block_id != bid);
                st.closed.push(bid.clone());
                Ok(json!({"block_id": bid, "revision": 2}))
            }
            "target.resolve" => {
                let query = params["queries"]
                    .as_array()
                    .and_then(|q| q.first())
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if let Some(block) = st.blocks.iter().find(|b| b.block_id == query) {
                    let label = st
                        .sessions
                        .iter()
                        .find(|(id, _)| id == &block.session_id)
                        .map(|(_, label)| label.as_str())
                        .unwrap_or("");
                    Ok(json!({
                        "results": [{
                            "query": query,
                            "status": "resolved",
                            "target": {
                                "kind": "session",
                                "session_id": block.session_id,
                                "label": label,
                            }
                        }]
                    }))
                } else {
                    Ok(json!({
                        "results": [{
                            "query": query,
                            "status": "not_found",
                        }]
                    }))
                }
            }
            other => Err(("method_not_found", format!("unknown method {other}"))),
        }
    }

    fn read_client_frame(stream: &mut UnixStream) -> Option<(u8, Vec<u8>)> {
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).ok()?;
        let opcode = head[0] & 0x0f;
        let len = match head[1] & 0x7f {
            n @ 0..=125 => usize::from(n),
            126 => {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).ok()?;
                usize::from(u16::from_be_bytes(ext))
            }
            127 => {
                let mut ext = [0u8; 8];
                stream.read_exact(&mut ext).ok()?;
                u64::from_be_bytes(ext) as usize
            }
            _ => unreachable!(),
        };
        let mut mask = [0u8; 4];
        stream.read_exact(&mut mask).ok()?;
        let mut payload = vec![0u8; len];
        if len > 0 {
            stream.read_exact(&mut payload).ok()?;
        }
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
        Some((opcode, payload))
    }

    fn write_server_text(stream: &mut UnixStream, value: &Value) {
        let payload = value.to_string();
        let bytes = payload.as_bytes();
        let mut header = vec![0x81];
        if bytes.len() < 126 {
            header.push(bytes.len() as u8);
        } else {
            header.push(126);
            header.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        let _ = stream.write_all(&header);
        let _ = stream.write_all(bytes);
        let _ = stream.flush();
    }

    #[test]
    fn rex_backend_launches_monitors_osc7501_previews_attaches_and_stops_agents() {
        let server = MockRexServer::start();
        let backend: Box<dyn AgentBackend> = Box::new(server.backend());
        let wt = tempfile::tempdir().unwrap();
        let wt_path = wt.path().canonicalize().unwrap();

        let launched = backend
            .launch_with_initial_prompt("Sixeight", "rui", 42, &wt_path, "feat/rex", Some("fix CI"))
            .unwrap();
        assert!(launched.created);
        assert_eq!(launched.identity, "rui-agent-Sixeight/rui-42");

        // Verify launched command has interactive claude (no --bg) + --name + prompt.
        {
            let st = server.state.lock().unwrap();
            assert_eq!(st.blocks.len(), 1);
            let cmd = &st.blocks[0].command;
            assert!(!cmd.iter().any(|arg| arg == "--bg"));
            assert_eq!(cmd[1], "--name");
            assert_eq!(cmd[2], "rui-agent-Sixeight/rui-42");
            assert!(cmd.ends_with(&["--".to_string(), "fix CI".to_string()]));
        }

        // Duplicate launch reuses the block and reports initial_prompt_error.
        let again = backend
            .launch_with_initial_prompt(
                "Sixeight",
                "rui",
                42,
                &wt_path,
                "feat/rex",
                Some("another"),
            )
            .unwrap();
        assert!(!again.created);
        assert!(again.initial_prompt_error.is_some());

        // OSC 7501 highest-priority state wins (blocked > working).
        {
            let mut st = server.state.lock().unwrap();
            st.blocks[0].records = vec![
                json!({"state": "working", "updated_at": "2026-11-28T00:00:02Z"}),
                json!({"state": "blocked", "kind": "permission", "updated_at": "2026-11-28T00:00:01Z"}),
            ];
        }
        assert_eq!(
            backend.agent_statuses().unwrap()["rui-agent-Sixeight/rui-42"],
            "blocked"
        );
        assert_eq!(
            backend.recent_output("rui-agent-Sixeight/rui-42").unwrap(),
            "hello from rex\n"
        );
        assert_eq!(
            backend.attach_target("rui-agent-Sixeight/rui-42").unwrap(),
            AgentAttachTarget::RexBlock {
                endpoint: server.endpoint.clone(),
                session_id: "session:test-1".into(),
                block_id: "block:test-1".into(),
                cwd: wt_path.clone(),
            }
        );

        // Non-zero exit maps to error; zero exit maps to done.
        {
            let mut st = server.state.lock().unwrap();
            st.blocks[0].last_exit = Some(json!({"exit_code": 1}));
        }
        assert_eq!(
            backend.agent_statuses().unwrap()["rui-agent-Sixeight/rui-42"],
            "error"
        );
        {
            let mut st = server.state.lock().unwrap();
            st.blocks[0].last_exit = Some(json!({"exit_code": 0}));
        }
        assert_eq!(
            backend.agent_statuses().unwrap()["rui-agent-Sixeight/rui-42"],
            "done"
        );

        // Stop closes the Rex block.
        backend.stop_agent("rui-agent-Sixeight/rui-42").unwrap();
        assert!(backend.sessions().unwrap().is_empty());
        assert_eq!(server.state.lock().unwrap().closed, ["block:test-1"]);
    }

    #[test]
    fn rex_block_label_caps_at_128_bytes_with_hash_suffix() {
        let short = "rui-agent-Sixeight/rui-42";
        assert_eq!(rex_block_label(short), short);

        let long = format!("rui-agent-worktree:{}", "a".repeat(200));
        let label = rex_block_label(&long);
        assert!(label.len() <= MAX_REX_LABEL_BYTES);
        assert!(label.starts_with("rui-agent-worktree:"));
        assert_ne!(label, rex_block_label(&format!("{long}b")));
    }

    #[test]
    fn rex_agent_state_derivation_follows_exit_and_osc7501_priority() {
        assert_eq!(derive_rex_agent_state(None, &[]), "idle");
        assert_eq!(
            derive_rex_agent_state(Some(&LastExit { exit_code: 0 }), &[]),
            "done"
        );
        assert_eq!(
            derive_rex_agent_state(Some(&LastExit { exit_code: 2 }), &[]),
            "error"
        );
        let records = vec![
            ProgramStatusRecord {
                state: "done".into(),
                updated_at: "2026-11-28T00:00:05Z".into(),
            },
            ProgramStatusRecord {
                state: "error".into(),
                updated_at: "2026-11-28T00:00:02Z".into(),
            },
            ProgramStatusRecord {
                state: "working".into(),
                updated_at: "2026-11-28T00:00:06Z".into(),
            },
        ];
        assert_eq!(derive_rex_agent_state(None, &records), "error");
    }

    #[test]
    fn resolve_session_for_block_reads_target_session_id_from_target_resolve() {
        let server = MockRexServer::start();
        {
            let mut st = server.state.lock().unwrap();
            st.sessions
                .push(("session:newmo".into(), "newmo-app".into()));
            st.blocks.push(MockBlock {
                session_id: "session:newmo".into(),
                block_id: "block:rui-pane".into(),
                label: "shell".into(),
                cwd: PathBuf::from("/tmp"),
                command: vec![],
                records: vec![],
                last_exit: None,
                output: String::new(),
                placement: "placed".into(),
            });
        }
        let mut client = RexControlClient::connect(&server.endpoint).unwrap();
        assert_eq!(
            resolve_session_for_block(&mut client, "block:rui-pane").as_deref(),
            Some("session:newmo")
        );
        assert_eq!(
            resolve_session_for_block(&mut client, "block:missing"),
            None
        );
    }

    #[test]
    fn resolve_target_session_prefers_rex_block_over_stale_rex_session_and_matches_label() {
        let server = MockRexServer::start();
        {
            let mut st = server.state.lock().unwrap();
            st.sessions
                .push(("session:newmo".into(), "newmo-app".into()));
            st.blocks.push(MockBlock {
                session_id: "session:newmo".into(),
                block_id: "block:rui-pane".into(),
                label: "shell".into(),
                cwd: PathBuf::from("/tmp"),
                command: vec![],
                records: vec![],
                last_exit: None,
                output: String::new(),
                placement: "placed".into(),
            });
        }
        let mut client = RexControlClient::connect(&server.endpoint).unwrap();
        let sessions = vec![
            SessionEntry {
                session_id: "session:test-1".into(),
                label: "work".into(),
            },
            SessionEntry {
                session_id: "session:newmo".into(),
                label: "newmo-app".into(),
            },
        ];

        // REX_BLOCK takes precedence over a stale REX_SESSION from before a window transfer.
        assert_eq!(
            resolve_target_session_from_env(
                &mut client,
                &sessions,
                Some("block:rui-pane"),
                Some("session:test-1"),
            )
            .unwrap(),
            "session:newmo"
        );

        // REX_SESSION can match either a session ID or a session label.
        assert_eq!(
            resolve_target_session_from_env(&mut client, &sessions, None, Some("newmo-app"))
                .unwrap(),
            "session:newmo"
        );
    }

    #[test]
    fn rex_backend_tracks_window_placement_and_detaches_placed_block_to_background() {
        let server = MockRexServer::start();
        let backend: Box<dyn AgentBackend> = Box::new(server.backend());
        let wt = tempfile::tempdir().unwrap();
        let wt_path = wt.path().canonicalize().unwrap();

        backend
            .launch_with_initial_prompt("Sixeight", "rui", 42, &wt_path, "feat/detach", None)
            .unwrap();

        let initial = backend.sessions().unwrap();
        assert_eq!(initial.len(), 1);
        assert!(!initial[0].in_window);
        let snap = backend.agent_status_snapshot().unwrap();
        assert!(snap.reports_window_attachment);
        assert!(snap.window_attached.is_empty());

        server.state.lock().unwrap().blocks[0].placement = "placed".into();
        assert!(backend.sessions().unwrap()[0].in_window);
        let snap = backend.agent_status_snapshot().unwrap();
        assert!(snap.window_attached.contains("rui-agent-Sixeight/rui-42"));

        assert!(detach_rex_block(&server.endpoint, "session:test-1", "block:test-1").unwrap());
        assert_eq!(server.state.lock().unwrap().detached, ["block:test-1"]);
        assert!(server.state.lock().unwrap().closed.is_empty());
        assert!(!backend.sessions().unwrap()[0].in_window);

        // Detaching an already detached block is a no-op returning false.
        assert!(!detach_rex_block(&server.endpoint, "session:test-1", "block:test-1").unwrap());
        assert_eq!(server.state.lock().unwrap().detached, ["block:test-1"]);
    }

    #[test]
    fn detach_current_rex_block_resolves_session_from_rex_block_and_detaches() {
        let server = MockRexServer::start();
        {
            let mut st = server.state.lock().unwrap();
            st.blocks.push(MockBlock {
                session_id: "session:test-1".into(),
                block_id: "block:attached".into(),
                label: "rui-agent-Sixeight/rui-9".into(),
                cwd: PathBuf::from("/tmp"),
                command: vec![],
                records: vec![],
                last_exit: None,
                output: String::new(),
                placement: "placed".into(),
            });
        }
        assert!(
            detach_current_rex_block_with_env(&server.endpoint, Some("block:attached"), None)
                .unwrap()
        );
        assert_eq!(server.state.lock().unwrap().detached, ["block:attached"]);
        assert!(
            !detach_current_rex_block_with_env(&server.endpoint, Some("block:attached"), None)
                .unwrap()
        );
        let err = detach_current_rex_block_with_env(&server.endpoint, None, None).unwrap_err();
        assert!(err.to_string().contains("REX_BLOCK"), "{err:#}");
    }

    #[test]
    fn rex_backend_launches_configured_codex_and_custom_cli_commands() {
        let server = MockRexServer::start();
        let codex_backend: Box<dyn AgentBackend> =
            Box::new(server.backend_with_cli(AgentCliConfig {
                preset: crate::agent_cli::AgentCliPreset::Auto,
                command: vec!["codex".into(), "-m".into(), "my-model".into()],
                one_shot_command: Vec::new(),
            }));
        let wt = tempfile::tempdir().unwrap();
        let wt_path = wt.path().canonicalize().unwrap();

        let launched = codex_backend
            .launch_with_initial_prompt("Sixeight", "rui", 11, &wt_path, "feat/codex", Some("fix"))
            .unwrap();
        assert!(launched.created);
        {
            let st = server.state.lock().unwrap();
            assert_eq!(st.blocks.len(), 1);
            let cmd = &st.blocks[0].command;
            assert_eq!(cmd[0], "codex");
            assert_eq!(cmd[1..3], ["-m", "my-model"]);
            assert!(
                cmd.iter()
                    .any(|arg| arg.starts_with("developer_instructions=")
                        && !arg.contains("SendMessage"))
            );
            assert!(cmd.ends_with(&["--".to_string(), "fix".to_string()]));
        }

        let custom_backend: Box<dyn AgentBackend> =
            Box::new(server.backend_with_cli(AgentCliConfig {
                preset: crate::agent_cli::AgentCliPreset::Custom,
                command: vec!["my-agent".into(), "--task".into(), "{prompt}".into()],
                one_shot_command: Vec::new(),
            }));
        let wt2 = tempfile::tempdir().unwrap();
        let wt2_path = wt2.path().canonicalize().unwrap();
        let launched = custom_backend
            .launch_with_initial_prompt(
                "Sixeight",
                "rui",
                12,
                &wt2_path,
                "feat/custom",
                Some("run"),
            )
            .unwrap();
        assert!(launched.created);
        let st = server.state.lock().unwrap();
        let cmd = &st.blocks[1].command;
        assert_eq!(cmd[0], "env");
        assert!(
            cmd.iter()
                .any(|arg| arg == "RUI_AGENT_IDENTITY=rui-agent-Sixeight/rui-12")
        );
        assert!(cmd.ends_with(&[
            "my-agent".to_string(),
            "--task".to_string(),
            "run".to_string(),
        ]));
    }

    #[test]
    fn rex_backend_sends_prompt_via_terminal_input_and_rejects_exited_sessions() {
        let server = MockRexServer::start();
        let backend: Box<dyn AgentBackend> = Box::new(server.backend());
        let wt = tempfile::tempdir().unwrap();
        let wt_path = wt.path().canonicalize().unwrap();

        let launched = backend
            .launch_with_initial_prompt("Sixeight", "rui", 42, &wt_path, "feat/send", None)
            .unwrap();

        // Even when OSC 7501 reports "done" (turn finished), the process is still alive.
        {
            let mut st = server.state.lock().unwrap();
            st.blocks[0].records =
                vec![json!({"state": "done", "updated_at": "2026-11-28T00:00:02Z"})];
        }

        backend
            .send_prompt(&launched.identity, "line 1\nline 2\n")
            .unwrap();

        {
            let st = server.state.lock().unwrap();
            assert_eq!(st.inputs.len(), 1);
            assert_eq!(st.inputs[0].0, "block:test-1");
            assert_eq!(
                st.inputs[0].1,
                json!({
                    "parts": [
                        { "paste": "line 1\nline 2" },
                        { "key": "enter" },
                    ]
                })
            );
        }

        assert!(backend.send_prompt(&launched.identity, "  \n").is_err());

        // Exited process cannot receive prompts.
        {
            let mut st = server.state.lock().unwrap();
            st.blocks[0].last_exit = Some(json!({"exit_code": 0}));
        }
        let err = backend
            .send_prompt(&launched.identity, "follow up")
            .unwrap_err()
            .to_string();
        assert!(err.contains("exited"), "{err}");
    }
}
