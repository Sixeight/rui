use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::background_agent::{
    OneShotAgentCommand, installed_executable, one_shot_repo_agent_system_prompt_for,
    repo_agent_mcp_config,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentCliPreset {
    #[default]
    Auto,
    Claude,
    Codex,
    Antigravity,
    Opencode,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedAgentCliPreset {
    Claude,
    Codex,
    Antigravity,
    Opencode,
    Custom,
}

impl ResolvedAgentCliPreset {
    pub fn default_program(self) -> Option<&'static str> {
        match self {
            Self::Claude => Some("claude"),
            Self::Codex => Some("codex"),
            Self::Antigravity => Some("agy"),
            Self::Opencode => Some("opencode"),
            Self::Custom => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Opencode => "opencode",
            Self::Custom => "custom",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentCliConfig {
    pub preset: AgentCliPreset,
    pub command: Vec<String>,
    pub one_shot_command: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentLaunchKind {
    Pr,
    Worktree,
    Repo,
}

impl AgentLaunchKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pr => "pr",
            Self::Worktree => "worktree",
            Self::Repo => "repo",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RuiMcpServer<'a> {
    pub rui_executable: &'a Path,
    pub owner: &'a str,
    pub repo: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct AgentLaunchContext<'a> {
    pub identity: &'a str,
    pub kind: AgentLaunchKind,
    pub cwd: &'a Path,
    pub system_prompt: &'a str,
    pub initial_prompt: Option<&'a str>,
    pub mcp_server: Option<RuiMcpServer<'a>>,
    pub owner: Option<&'a str>,
    pub repo: Option<&'a str>,
    pub pr_number: Option<u64>,
    pub branch: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentLaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl AgentLaunchSpec {
    pub fn argv_with_env(&self) -> Vec<String> {
        let mut argv = Vec::new();
        if !self.env.is_empty() {
            argv.push("env".to_string());
            for (key, value) in &self.env {
                argv.push(format!("{key}={value}"));
            }
            argv.push("--".to_string());
        }
        argv.push(self.program.to_string_lossy().into_owned());
        argv.extend(self.args.iter().cloned());
        argv
    }
}

fn infer_preset_from_program(program: &str) -> ResolvedAgentCliPreset {
    let name = Path::new(program)
        .file_stem()
        .or_else(|| Path::new(program).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or(program)
        .to_ascii_lowercase();
    match name.as_str() {
        "claude" => ResolvedAgentCliPreset::Claude,
        "codex" => ResolvedAgentCliPreset::Codex,
        "agy" | "antigravity" => ResolvedAgentCliPreset::Antigravity,
        "opencode" => ResolvedAgentCliPreset::Opencode,
        _ => ResolvedAgentCliPreset::Custom,
    }
}

fn toml_string(value: &str) -> String {
    // JSON basic strings use identical escaping rules to TOML basic strings.
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn non_empty_prompt(prompt: Option<&str>) -> Option<&str> {
    prompt.filter(|prompt| !prompt.trim().is_empty())
}

fn combine_prompts(system_prompt: &str, prompt: &str) -> String {
    if system_prompt.trim().is_empty() {
        prompt.to_string()
    } else {
        format!("{system_prompt}\n\n{prompt}")
    }
}

fn expand_placeholders(template: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (needle, value) in replacements {
        if out.contains(needle) {
            out = out.replace(needle, value);
        }
    }
    out
}

impl AgentCliConfig {
    pub fn claude(program: impl Into<PathBuf>) -> Self {
        Self {
            preset: AgentCliPreset::Claude,
            command: vec![program.into().to_string_lossy().into_owned()],
            one_shot_command: Vec::new(),
        }
    }

    pub fn resolved_preset(&self) -> ResolvedAgentCliPreset {
        match self.preset {
            AgentCliPreset::Auto => self
                .command
                .first()
                .map(|program| infer_preset_from_program(program))
                .unwrap_or(ResolvedAgentCliPreset::Claude),
            AgentCliPreset::Claude => ResolvedAgentCliPreset::Claude,
            AgentCliPreset::Codex => ResolvedAgentCliPreset::Codex,
            AgentCliPreset::Antigravity => ResolvedAgentCliPreset::Antigravity,
            AgentCliPreset::Opencode => ResolvedAgentCliPreset::Opencode,
            AgentCliPreset::Custom => ResolvedAgentCliPreset::Custom,
        }
    }

    pub fn is_claude(&self) -> bool {
        self.resolved_preset() == ResolvedAgentCliPreset::Claude
    }

    pub fn program_name(&self) -> Option<&str> {
        self.command
            .first()
            .filter(|program| !program.is_empty())
            .map(String::as_str)
            .or_else(|| self.resolved_preset().default_program())
    }

    pub fn program_and_base_args(&self) -> Result<(PathBuf, Vec<String>)> {
        if let Some((program, rest)) = self.command.split_first() {
            if program.is_empty() {
                bail!("Background agent command program must not be empty");
            }
            return Ok((PathBuf::from(program), rest.to_vec()));
        }
        let Some(default_program) = self.resolved_preset().default_program() else {
            bail!("Custom background agent requires [agent].command to be configured");
        };
        Ok((PathBuf::from(default_program), Vec::new()))
    }

    pub fn build_interactive_launch(
        &self,
        ctx: &AgentLaunchContext<'_>,
    ) -> Result<AgentLaunchSpec> {
        let (program, base_args) = self.program_and_base_args()?;
        let initial_prompt = non_empty_prompt(ctx.initial_prompt);
        let mcp_json = ctx
            .mcp_server
            .map(|mcp| repo_agent_mcp_config(mcp.rui_executable, mcp.owner, mcp.repo).to_string());

        match self.resolved_preset() {
            ResolvedAgentCliPreset::Claude => {
                let mut args = base_args;
                args.push("--name".to_string());
                args.push(ctx.identity.to_string());
                if let Some(config) = mcp_json {
                    args.push("--mcp-config".to_string());
                    args.push(config);
                }
                args.push("--append-system-prompt".to_string());
                args.push(ctx.system_prompt.to_string());
                if let Some(prompt) = initial_prompt {
                    args.push("--".to_string());
                    args.push(prompt.to_string());
                }
                Ok(AgentLaunchSpec {
                    program,
                    args,
                    env: Vec::new(),
                })
            }
            ResolvedAgentCliPreset::Codex => {
                let mut args = base_args;
                args.push("-c".to_string());
                args.push(format!(
                    "developer_instructions={}",
                    toml_string(ctx.system_prompt)
                ));
                if let Some(mcp) = ctx.mcp_server {
                    let rui_bin = mcp.rui_executable.to_string_lossy();
                    let repo_slug = format!("{}/{}", mcp.owner, mcp.repo);
                    args.push("-c".to_string());
                    args.push(format!("mcp_servers.rui.command={}", toml_string(&rui_bin)));
                    args.push("-c".to_string());
                    args.push(format!(
                        "mcp_servers.rui.args=[\"mcp\",\"--repo\",{}]",
                        toml_string(&repo_slug)
                    ));
                }
                if let Some(prompt) = initial_prompt {
                    args.push("--".to_string());
                    args.push(prompt.to_string());
                }
                Ok(AgentLaunchSpec {
                    program,
                    args,
                    env: Vec::new(),
                })
            }
            ResolvedAgentCliPreset::Antigravity => {
                let mut args = base_args;
                if let Some(prompt) = initial_prompt {
                    args.push("--prompt-interactive".to_string());
                    args.push(combine_prompts(ctx.system_prompt, prompt));
                }
                Ok(AgentLaunchSpec {
                    program,
                    args,
                    env: Vec::new(),
                })
            }
            ResolvedAgentCliPreset::Opencode => {
                let mut args = base_args;
                if let Some(prompt) = initial_prompt {
                    args.push("--prompt".to_string());
                    args.push(combine_prompts(ctx.system_prompt, prompt));
                }
                Ok(AgentLaunchSpec {
                    program,
                    args,
                    env: Vec::new(),
                })
            }
            ResolvedAgentCliPreset::Custom => {
                let cwd_str = ctx.cwd.to_string_lossy().into_owned();
                let rui_bin = ctx
                    .mcp_server
                    .map(|mcp| mcp.rui_executable.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let repo_slug = match (ctx.owner, ctx.repo) {
                    (Some(owner), Some(repo)) => format!("{owner}/{repo}"),
                    _ => String::new(),
                };
                let pr_str = ctx
                    .pr_number
                    .map(|number| number.to_string())
                    .unwrap_or_default();
                let branch_str = ctx.branch.unwrap_or_default();
                let prompt_str = initial_prompt.unwrap_or_default();
                let mcp_str = mcp_json.as_deref().unwrap_or_default();

                let replacements = [
                    ("{identity}", ctx.identity),
                    ("{cwd}", cwd_str.as_str()),
                    ("{system_prompt}", ctx.system_prompt),
                    ("{prompt}", prompt_str),
                    ("{mcp_config}", mcp_str),
                    ("{rui_bin}", rui_bin.as_str()),
                    ("{repo}", repo_slug.as_str()),
                    ("{branch}", branch_str),
                    ("{pr}", pr_str.as_str()),
                ];

                let args = base_args
                    .iter()
                    .map(|arg| expand_placeholders(arg, &replacements))
                    .collect();

                let mut env = vec![
                    ("RUI_AGENT_IDENTITY".to_string(), ctx.identity.to_string()),
                    ("RUI_AGENT_KIND".to_string(), ctx.kind.as_str().to_string()),
                    ("RUI_AGENT_CWD".to_string(), cwd_str),
                    (
                        "RUI_AGENT_SYSTEM_PROMPT".to_string(),
                        ctx.system_prompt.to_string(),
                    ),
                ];
                if let Some(prompt) = initial_prompt {
                    env.push(("RUI_AGENT_PROMPT".to_string(), prompt.to_string()));
                }
                if let Some(config) = mcp_json {
                    env.push(("RUI_AGENT_MCP_CONFIG".to_string(), config));
                }
                if !rui_bin.is_empty() {
                    env.push(("RUI_AGENT_RUI_BIN".to_string(), rui_bin));
                }
                if !repo_slug.is_empty() {
                    env.push(("RUI_AGENT_REPO".to_string(), repo_slug));
                }
                if !branch_str.is_empty() {
                    env.push(("RUI_AGENT_BRANCH".to_string(), branch_str.to_string()));
                }
                if !pr_str.is_empty() {
                    env.push(("RUI_AGENT_PR".to_string(), pr_str));
                }

                Ok(AgentLaunchSpec { program, args, env })
            }
        }
    }

    pub fn build_one_shot_command(
        &self,
        owner: &str,
        repo: &str,
        checkout: &Path,
        status: &Path,
        prompt: &str,
    ) -> Result<OneShotAgentCommand> {
        if prompt.trim().is_empty() {
            bail!("Give an instruction for the repo Agent");
        }
        let rui = installed_executable(
            std::env::current_exe().context("Could not locate the rui executable")?,
        );
        let mcp_config = repo_agent_mcp_config(&rui, owner, repo).to_string();
        let system_prompt =
            one_shot_repo_agent_system_prompt_for(owner, repo, checkout, status, self.is_claude());

        if let Some((program, rest)) = self.one_shot_command.split_first() {
            if program.is_empty() {
                bail!("[agent].one_shot_command program must not be empty");
            }
            let cwd_str = checkout.to_string_lossy().into_owned();
            let rui_bin = rui.to_string_lossy().into_owned();
            let repo_slug = format!("{owner}/{repo}");
            let replacements = [
                ("{cwd}", cwd_str.as_str()),
                ("{system_prompt}", system_prompt.as_str()),
                ("{prompt}", prompt),
                ("{mcp_config}", mcp_config.as_str()),
                ("{rui_bin}", rui_bin.as_str()),
                ("{repo}", repo_slug.as_str()),
            ];
            let has_prompt_placeholder = rest.iter().any(|arg| arg.contains("{prompt}"));
            let mut args: Vec<String> = rest
                .iter()
                .map(|arg| expand_placeholders(arg, &replacements))
                .collect();
            if !has_prompt_placeholder {
                args.push(prompt.to_string());
            }
            let env = vec![
                ("RUI_AGENT_KIND".to_string(), "repo_one_shot".to_string()),
                ("RUI_AGENT_CWD".to_string(), cwd_str),
                ("RUI_AGENT_SYSTEM_PROMPT".to_string(), system_prompt),
                ("RUI_AGENT_PROMPT".to_string(), prompt.to_string()),
                ("RUI_AGENT_MCP_CONFIG".to_string(), mcp_config),
                ("RUI_AGENT_RUI_BIN".to_string(), rui_bin),
                ("RUI_AGENT_REPO".to_string(), repo_slug),
            ];
            return Ok(OneShotAgentCommand {
                program: PathBuf::from(program),
                args,
                cwd: checkout.to_path_buf(),
                env,
            });
        }

        let (program, base_args) = self.program_and_base_args()?;
        match self.resolved_preset() {
            ResolvedAgentCliPreset::Claude => {
                let mut args = base_args;
                args.extend([
                    "--print".into(),
                    "--no-session-persistence".into(),
                    "--mcp-config".into(),
                    mcp_config,
                    "--allowedTools".into(),
                    "mcp__rui__*".into(),
                    "--append-system-prompt".into(),
                    system_prompt,
                    "--".into(),
                    prompt.to_string(),
                ]);
                Ok(OneShotAgentCommand {
                    program,
                    args,
                    cwd: checkout.to_path_buf(),
                    env: Vec::new(),
                })
            }
            ResolvedAgentCliPreset::Codex => {
                let rui_bin = rui.to_string_lossy();
                let repo_slug = format!("{owner}/{repo}");
                let mut args = base_args;
                args.extend([
                    "exec".into(),
                    "-c".into(),
                    format!("developer_instructions={}", toml_string(&system_prompt)),
                    "-c".into(),
                    format!("mcp_servers.rui.command={}", toml_string(&rui_bin)),
                    "-c".into(),
                    format!(
                        "mcp_servers.rui.args=[\"mcp\",\"--repo\",{}]",
                        toml_string(&repo_slug)
                    ),
                    "--".into(),
                    prompt.to_string(),
                ]);
                Ok(OneShotAgentCommand {
                    program,
                    args,
                    cwd: checkout.to_path_buf(),
                    env: Vec::new(),
                })
            }
            ResolvedAgentCliPreset::Antigravity => {
                let mut args = base_args;
                args.extend(["--print".into(), combine_prompts(&system_prompt, prompt)]);
                Ok(OneShotAgentCommand {
                    program,
                    args,
                    cwd: checkout.to_path_buf(),
                    env: Vec::new(),
                })
            }
            ResolvedAgentCliPreset::Opencode => {
                let mut args = base_args;
                args.extend(["run".into(), combine_prompts(&system_prompt, prompt)]);
                Ok(OneShotAgentCommand {
                    program,
                    args,
                    cwd: checkout.to_path_buf(),
                    env: Vec::new(),
                })
            }
            ResolvedAgentCliPreset::Custom => {
                bail!(
                    "Configure [agent].one_shot_command to use one-shot repo Agent with a custom agent"
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ctx<'a>(cwd: &'a Path, prompt: Option<&'a str>) -> AgentLaunchContext<'a> {
        AgentLaunchContext {
            identity: "rui-agent-owner/repo-7",
            kind: AgentLaunchKind::Pr,
            cwd,
            system_prompt: "Target PR #7",
            initial_prompt: prompt,
            mcp_server: None,
            owner: Some("owner"),
            repo: Some("repo"),
            pr_number: Some(7),
            branch: Some("feat"),
        }
    }

    #[test]
    fn preset_auto_infers_known_cli_binaries_and_falls_back_to_custom() {
        assert_eq!(
            AgentCliConfig::default().resolved_preset(),
            ResolvedAgentCliPreset::Claude
        );
        for (cmd, expected) in [
            ("/usr/local/bin/claude", ResolvedAgentCliPreset::Claude),
            ("codex", ResolvedAgentCliPreset::Codex),
            ("/opt/bin/codex", ResolvedAgentCliPreset::Codex),
            ("agy", ResolvedAgentCliPreset::Antigravity),
            ("antigravity", ResolvedAgentCliPreset::Antigravity),
            ("opencode", ResolvedAgentCliPreset::Opencode),
            ("my-agent-wrapper", ResolvedAgentCliPreset::Custom),
        ] {
            let cfg = AgentCliConfig {
                preset: AgentCliPreset::Auto,
                command: vec![cmd.into()],
                one_shot_command: Vec::new(),
            };
            assert_eq!(cfg.resolved_preset(), expected, "{cmd}");
        }

        let explicit = AgentCliConfig {
            preset: AgentCliPreset::Codex,
            command: vec!["my-wrapper".into()],
            one_shot_command: Vec::new(),
        };
        assert_eq!(explicit.resolved_preset(), ResolvedAgentCliPreset::Codex);
    }

    #[test]
    fn codex_preset_passes_developer_instructions_mcp_and_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AgentCliConfig {
            preset: AgentCliPreset::Auto,
            command: vec!["codex".into(), "-m".into(), "my-model".into()],
            one_shot_command: Vec::new(),
        };
        let rui = PathBuf::from("/usr/local/bin/rui");
        let ctx = AgentLaunchContext {
            identity: "rui-agent-repo:owner/repo",
            kind: AgentLaunchKind::Repo,
            cwd: dir.path(),
            system_prompt: "Line 1\n\"quoted\"",
            initial_prompt: Some("--fix CI"),
            mcp_server: Some(RuiMcpServer {
                rui_executable: &rui,
                owner: "owner",
                repo: "repo",
            }),
            owner: Some("owner"),
            repo: Some("repo"),
            pr_number: None,
            branch: None,
        };
        let spec = cfg.build_interactive_launch(&ctx).unwrap();
        assert_eq!(spec.program, PathBuf::from("codex"));
        assert!(spec.env.is_empty());
        assert_eq!(
            spec.args,
            vec![
                "-m",
                "my-model",
                "-c",
                "developer_instructions=\"Line 1\\n\\\"quoted\\\"\"",
                "-c",
                "mcp_servers.rui.command=\"/usr/local/bin/rui\"",
                "-c",
                "mcp_servers.rui.args=[\"mcp\",\"--repo\",\"owner/repo\"]",
                "--",
                "--fix CI",
            ]
        );
    }

    #[test]
    fn antigravity_and_opencode_presets_build_interactive_and_one_shot_args() {
        let dir = tempfile::tempdir().unwrap();
        let status = dir.path().join("status.json");

        let agy = AgentCliConfig {
            preset: AgentCliPreset::Auto,
            command: vec!["agy".into()],
            one_shot_command: Vec::new(),
        };
        let a_no_prompt = agy
            .build_interactive_launch(&sample_ctx(dir.path(), None))
            .unwrap();
        assert!(a_no_prompt.args.is_empty());
        let a_with_prompt = agy
            .build_interactive_launch(&sample_ctx(dir.path(), Some("review")))
            .unwrap();
        assert_eq!(
            a_with_prompt.args,
            vec!["--prompt-interactive", "Target PR #7\n\nreview"]
        );
        let a_one_shot = agy
            .build_one_shot_command("owner", "repo", dir.path(), &status, "list failing PRs")
            .unwrap();
        assert_eq!(a_one_shot.program, PathBuf::from("agy"));
        assert_eq!(a_one_shot.args[0], "--print");
        assert!(a_one_shot.args[1].contains("list failing PRs"));
        assert!(!a_one_shot.args[1].contains("SendMessage"));
        assert!(!a_one_shot.args[1].contains("Monitor"));

        let opencode = AgentCliConfig {
            preset: AgentCliPreset::Auto,
            command: vec!["opencode".into(), "-m".into(), "my-model".into()],
            one_shot_command: Vec::new(),
        };
        let o_with_prompt = opencode
            .build_interactive_launch(&sample_ctx(dir.path(), Some("fix tests")))
            .unwrap();
        assert_eq!(
            o_with_prompt.args,
            vec!["-m", "my-model", "--prompt", "Target PR #7\n\nfix tests"]
        );
        let o_one_shot = opencode
            .build_one_shot_command("owner", "repo", dir.path(), &status, "triage")
            .unwrap();
        assert_eq!(o_one_shot.args[..3], ["-m", "my-model", "run"]);
        assert!(o_one_shot.args[3].contains("triage"));
    }

    #[test]
    fn custom_preset_expands_placeholders_and_sets_env_and_supports_one_shot_override() {
        let dir = tempfile::tempdir().unwrap();
        let status = dir.path().join("status.json");
        let cfg = AgentCliConfig {
            preset: AgentCliPreset::Custom,
            command: vec![
                "my-agent".into(),
                "--id={identity}".into(),
                "--system".into(),
                "{system_prompt}".into(),
                "--task".into(),
                "{prompt}".into(),
            ],
            one_shot_command: vec!["my-agent-oneshot".into(), "--repo".into(), "{repo}".into()],
        };
        let spec = cfg
            .build_interactive_launch(&sample_ctx(dir.path(), Some("check diff")))
            .unwrap();
        assert_eq!(spec.program, PathBuf::from("my-agent"));
        assert_eq!(
            spec.args,
            vec![
                "--id=rui-agent-owner/repo-7",
                "--system",
                "Target PR #7",
                "--task",
                "check diff",
            ]
        );
        assert!(
            spec.env
                .iter()
                .any(|(k, v)| k == "RUI_AGENT_IDENTITY" && v == "rui-agent-owner/repo-7")
        );
        assert!(
            spec.env
                .iter()
                .any(|(k, v)| k == "RUI_AGENT_PROMPT" && v == "check diff")
        );
        assert!(
            spec.env
                .iter()
                .any(|(k, v)| k == "RUI_AGENT_PR" && v == "7")
        );
        assert!(spec.argv_with_env().starts_with(&["env".to_string()]));

        let one_shot = cfg
            .build_one_shot_command("owner", "repo", dir.path(), &status, "mute bots")
            .unwrap();
        assert_eq!(one_shot.program, PathBuf::from("my-agent-oneshot"));
        assert_eq!(one_shot.args, vec!["--repo", "owner/repo", "mute bots"]);
        assert!(
            one_shot
                .env
                .iter()
                .any(|(k, v)| k == "RUI_AGENT_PROMPT" && v == "mute bots")
        );
    }

    #[test]
    fn custom_preset_without_command_or_one_shot_command_errors_clearly() {
        let dir = tempfile::tempdir().unwrap();
        let status = dir.path().join("status.json");
        let empty_custom = AgentCliConfig {
            preset: AgentCliPreset::Custom,
            command: Vec::new(),
            one_shot_command: Vec::new(),
        };
        assert!(
            empty_custom
                .build_interactive_launch(&sample_ctx(dir.path(), None))
                .unwrap_err()
                .to_string()
                .contains("[agent].command")
        );

        let no_one_shot = AgentCliConfig {
            preset: AgentCliPreset::Custom,
            command: vec!["my-agent".into()],
            one_shot_command: Vec::new(),
        };
        assert!(
            no_one_shot
                .build_one_shot_command("owner", "repo", dir.path(), &status, "hi")
                .unwrap_err()
                .to_string()
                .contains("[agent].one_shot_command")
        );
    }

    #[test]
    fn codex_one_shot_uses_exec_with_mcp_and_developer_instructions() {
        let dir = tempfile::tempdir().unwrap();
        let status = dir.path().join("status.json");
        let cfg = AgentCliConfig {
            preset: AgentCliPreset::Codex,
            command: vec!["codex".into(), "--model".into(), "my-model".into()],
            one_shot_command: Vec::new(),
        };
        let cmd = cfg
            .build_one_shot_command("owner", "repo", dir.path(), &status, "--mute bots")
            .unwrap();
        assert_eq!(cmd.program, PathBuf::from("codex"));
        assert_eq!(cmd.args[..3], ["--model", "my-model", "exec"]);
        assert!(
            cmd.args
                .iter()
                .any(|a| a.starts_with("developer_instructions=")
                    && !a.contains("SendMessage")
                    && !a.contains("Monitor"))
        );
        assert!(
            cmd.args
                .iter()
                .any(|a| a.starts_with("mcp_servers.rui.command="))
        );
        assert!(
            cmd.args
                .iter()
                .any(|a| a == "mcp_servers.rui.args=[\"mcp\",\"--repo\",\"owner/repo\"]")
        );
        assert_eq!(cmd.args[cmd.args.len() - 2..], ["--", "--mute bots"]);
    }
}
