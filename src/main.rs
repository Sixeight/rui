mod events;
mod mcp;
mod request;
mod setup;

use anyhow::Result;
use rui_core::telemetry;
use rui_tui::app::App;
use tracing::Instrument;

#[derive(Debug, PartialEq, Eq)]
struct StartupArgs {
    local_mode: bool,
    logo_mode: bool,
    pr_target: Option<String>,
    org: Option<String>,
}

const HELP: &str = "\
TUI client for reviewing GitHub pull requests

Usage: rui [OPTIONS] [PR]
       rui doctor
       rui config init [--force]
       rui request add|done|list ...

Arguments:
  [PR]  Pull request URL or number to open

Options:
      --local      Review the current repository's local changes without GitHub
      --org OWNER  List pull requests across every repository of OWNER
      --logo       Preview the startup splash logo animation
  -h, --help       Print help
  -V, --version    Print version

Commands:
  doctor       Check git remote, GitHub CLI auth, config, and optional tools
  config init  Write a commented starter config.toml (--force to overwrite)
  request      Queue a PR for the user to merge, approve, or review (rui request for usage)

Integrations (used by background Agents and multiplexers):
  rui mcp --repo OWNER/REPO     Serve MCP tools over stdio for the running rui
  rui events --repo OWNER/REPO  Stream JSON events when PRs change in rui
  rui detach [--block BLOCK_ID] Detach the current Rex pane back to background

Configuration: $XDG_CONFIG_HOME/rui/config.toml (default: ~/.config/rui/config.toml)";

#[derive(Debug, PartialEq, Eq)]
enum Info {
    Help,
    Version,
}

fn info_request<I>(args: I) -> Option<Info>
where
    I: IntoIterator,
    I::Item: Into<String>,
{
    args.into_iter()
        .skip(1)
        .find_map(|arg| match arg.into().as_str() {
            "--help" | "-h" => Some(Info::Help),
            "--version" | "-V" => Some(Info::Version),
            _ => None,
        })
}

fn parse_startup_args<I>(args: I) -> Result<StartupArgs>
where
    I: IntoIterator,
    I::Item: Into<String>,
{
    let mut local_mode = false;
    let mut logo_mode = false;
    let mut pr_target = None;
    let mut org = None;

    let mut args = args.into_iter().skip(1).map(Into::into);
    while let Some(arg) = args.next() {
        if arg == "--org" {
            let owner = args
                .next()
                .filter(|owner| !owner.is_empty() && !owner.starts_with('-'))
                .ok_or_else(|| anyhow::anyhow!("--org expects an owner, e.g. --org acme"))?;
            org = Some(owner);
            continue;
        }
        if let Some(owner) = arg.strip_prefix("--org=") {
            anyhow::ensure!(!owner.is_empty(), "--org expects an owner, e.g. --org acme");
            org = Some(owner.to_string());
            continue;
        }
        if arg == "--local" {
            local_mode = true;
            continue;
        }
        if arg == "--logo" {
            logo_mode = true;
            continue;
        }

        if arg.starts_with('-') {
            anyhow::bail!("unknown option: {arg}");
        }

        if pr_target.is_some() {
            anyhow::bail!("expected at most one PR URL or number");
        }
        pr_target = Some(arg);
    }

    if logo_mode && (local_mode || pr_target.is_some()) {
        anyhow::bail!("--logo cannot be combined with --local or a PR URL or number");
    }

    if local_mode && pr_target.is_some() {
        anyhow::bail!("--local cannot be combined with a PR URL or number");
    }

    if org.is_some() && (local_mode || logo_mode) {
        anyhow::bail!("--org cannot be combined with --local or --logo");
    }

    Ok(StartupArgs {
        local_mode,
        logo_mode,
        pr_target,
        org,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum RepoCommand {
    Mcp,
    Events,
}

fn repo_command<I>(args: I) -> Option<(RepoCommand, Result<(String, String)>)>
where
    I: IntoIterator,
    I::Item: Into<String>,
{
    let args: Vec<String> = args.into_iter().skip(1).map(Into::into).collect();
    let command = match args.first().map(String::as_str) {
        Some("mcp") => RepoCommand::Mcp,
        Some("events") => RepoCommand::Events,
        _ => return None,
    };
    let name = &args[0];
    Some((
        command,
        match &args[1..] {
            [flag, repository] if flag == "--repo" => repository
                .split_once('/')
                .filter(|(owner, repo)| !owner.is_empty() && !repo.is_empty())
                .map(|(owner, repo)| (owner.to_string(), repo.to_string()))
                .ok_or_else(|| anyhow::anyhow!("expected --repo OWNER/REPO")),
            _ => Err(anyhow::anyhow!("usage: rui {name} --repo OWNER/REPO")),
        },
    ))
}

#[derive(Debug, PartialEq, Eq)]
enum SetupCommand {
    Doctor,
    ConfigInit { force: bool },
}

fn setup_command<I>(args: I) -> Option<Result<SetupCommand>>
where
    I: IntoIterator,
    I::Item: Into<String>,
{
    let args: Vec<String> = args.into_iter().skip(1).map(Into::into).collect();
    match args.first().map(String::as_str) {
        Some("doctor") => Some(match &args[1..] {
            [] => Ok(SetupCommand::Doctor),
            _ => Err(anyhow::anyhow!("usage: rui doctor")),
        }),
        Some("config") => Some(match &args[1..] {
            [sub] if sub == "init" => Ok(SetupCommand::ConfigInit { force: false }),
            [sub, flag] if sub == "init" && flag == "--force" => {
                Ok(SetupCommand::ConfigInit { force: true })
            }
            _ => Err(anyhow::anyhow!("usage: rui config init [--force]")),
        }),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum WakuBackgroundCommand {
    Hooks {
        worktree: std::path::PathBuf,
        hooks: Vec<String>,
    },
    Fetch {
        root: std::path::PathBuf,
        worktree: std::path::PathBuf,
        merge_ref: Option<String>,
    },
}

fn waku_background_command<I>(args: I) -> Option<Result<WakuBackgroundCommand>>
where
    I: IntoIterator,
    I::Item: Into<std::ffi::OsString>,
{
    let args: Vec<std::ffi::OsString> = args.into_iter().skip(1).map(Into::into).collect();
    match args.first().and_then(|arg| arg.to_str()) {
        Some("__background-hooks") => Some((|| {
            let worktree = args
                .get(1)
                .filter(|arg| !arg.is_empty())
                .map(std::path::PathBuf::from)
                .ok_or_else(|| {
                    anyhow::anyhow!("usage: rui __background-hooks WORKTREE [-- HOOK...]")
                })?;
            let hooks = match args.get(2) {
                None => Vec::new(),
                Some(sep) if sep == "--" => args[3..]
                    .iter()
                    .map(|hook| {
                        hook.to_str()
                            .map(str::to_string)
                            .ok_or_else(|| anyhow::anyhow!("non-UTF-8 hook command"))
                    })
                    .collect::<Result<Vec<_>>>()?,
                Some(_) => {
                    anyhow::bail!("usage: rui __background-hooks WORKTREE [-- HOOK...]")
                }
            };
            Ok(WakuBackgroundCommand::Hooks { worktree, hooks })
        })()),
        Some("__background-fetch") => Some((|| {
            let root = args
                .get(1)
                .filter(|arg| !arg.is_empty())
                .map(std::path::PathBuf::from)
                .ok_or_else(|| {
                    anyhow::anyhow!("usage: rui __background-fetch ROOT WORKTREE [MERGE_REF]")
                })?;
            let worktree = args
                .get(2)
                .filter(|arg| !arg.is_empty())
                .map(std::path::PathBuf::from)
                .ok_or_else(|| {
                    anyhow::anyhow!("usage: rui __background-fetch ROOT WORKTREE [MERGE_REF]")
                })?;
            let merge_ref = match args.get(3) {
                None => None,
                Some(value) if args.len() == 4 => Some(
                    value
                        .to_str()
                        .map(str::to_string)
                        .ok_or_else(|| anyhow::anyhow!("non-UTF-8 merge ref"))?,
                ),
                Some(_) => {
                    anyhow::bail!("usage: rui __background-fetch ROOT WORKTREE [MERGE_REF]")
                }
            };
            Ok(WakuBackgroundCommand::Fetch {
                root,
                worktree,
                merge_ref,
            })
        })()),
        _ => None,
    }
}

fn detach_command<I>(args: I) -> Option<Result<Option<String>>>
where
    I: IntoIterator,
    I::Item: Into<String>,
{
    let args: Vec<String> = args.into_iter().skip(1).map(Into::into).collect();
    if args.first().map(String::as_str) != Some("detach") {
        return None;
    }
    Some(match &args[1..] {
        [] => Ok(None),
        [flag, block_id] if flag == "--block" && !block_id.is_empty() => Ok(Some(block_id.clone())),
        _ => Err(anyhow::anyhow!("usage: rui detach [--block BLOCK_ID]")),
    })
}

fn main() {
    const STACK_SIZE: usize = 128 * 1024 * 1024; // 128 MB

    if let Some(request) = waku_background_command(std::env::args_os()) {
        let result = request.and_then(|command| match command {
            WakuBackgroundCommand::Hooks { worktree, hooks } => {
                rui_core::local::run_waku_background_hooks(&worktree, &hooks)
            }
            WakuBackgroundCommand::Fetch {
                root,
                worktree,
                merge_ref,
            } => rui_core::local::run_waku_background_fetch(&root, &worktree, merge_ref.as_deref()),
        });
        if let Err(error) = result {
            eprintln!("Error: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    match info_request(std::env::args()) {
        Some(Info::Help) => return println!("{HELP}"),
        Some(Info::Version) => return println!("rui {}", env!("CARGO_PKG_VERSION")),
        None => {}
    }

    if let Some((command, request)) = repo_command(std::env::args()) {
        let result = request.and_then(|(owner, repo)| match command {
            RepoCommand::Mcp => mcp::serve(&owner, &repo),
            RepoCommand::Events => events::watch(&owner, &repo),
        });
        if let Err(error) = result {
            eprintln!("Error: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    if let Some(command) = request::request_command(std::env::args()) {
        if let Err(error) = command.and_then(request::run) {
            eprintln!("Error: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    if let Some(request) = detach_command(std::env::args()) {
        let result = request.and_then(|block_id| {
            rui_core::rex_agent::detach_current_rex_block(block_id.as_deref())
        });
        if let Err(error) = result {
            eprintln!("Error: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    if let Some(request) = setup_command(std::env::args()) {
        let result = request.and_then(|command| match command {
            SetupCommand::Doctor => setup::run_doctor(),
            SetupCommand::ConfigInit { force } => setup::run_config_init(force),
        });
        if let Err(error) = result {
            eprintln!("Error: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    if let Ok(args) = parse_startup_args(std::env::args())
        && args.logo_mode
    {
        if let Err(error) = rui_tui::app::run_logo_preview() {
            eprintln!("Error: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    rui_tui::rex_resume::take_token_from_env();

    let thread = std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed to build tokio runtime");
            rt.block_on(async_main())
        })
        .expect("failed to spawn main thread");

    match thread.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
        Err(_) => std::process::exit(1),
    }
}

async fn async_main() -> Result<()> {
    let telemetry = telemetry::init(env!("CARGO_PKG_NAME"));
    let result = run_application().await;
    telemetry.shutdown();

    if let Err(error) = &result {
        eprintln!("Error: {error:#}");
    }

    let code = if result.is_err() { 1 } else { 0 };
    std::process::exit(code);
}

async fn run_application() -> Result<()> {
    let mut app = async {
        let result = (|| {
            let startup_args = parse_startup_args(std::env::args())?;
            let analyzer = std::sync::Arc::new(rui_tree_sitter::LanguageRegistry::with_builtins());
            let app = if startup_args.local_mode {
                App::new_local_with_source_analyzer(analyzer)?
            } else if let Some(org) = startup_args.org.as_deref() {
                App::new_for_org_with_source_analyzer(
                    org,
                    startup_args.pr_target.as_deref(),
                    analyzer,
                )?
            } else {
                App::new_for_pr_target_with_source_analyzer(
                    startup_args.pr_target.as_deref(),
                    analyzer,
                )?
            };
            Ok::<_, anyhow::Error>(app)
        })();
        if result.is_err() {
            telemetry::record_error("application", "startup");
            tracing::error!(
                error.type = "startup",
                "startup_failed"
            );
        }
        result
    }
    .instrument(tracing::info_span!("rui.startup"))
    .await?;

    let session_span = telemetry::session_span(app.local_mode());
    async {
        let result = app.run().await;
        if result.is_err() {
            telemetry::record_error("application", "run");
            tracing::error!(
                error.type = "application",
                "application_failed"
            );
        }
        result
    }
    .instrument(session_span)
    .await
}

#[cfg(test)]
mod tests {
    use super::{
        HELP, Info, RepoCommand, SetupCommand, StartupArgs, WakuBackgroundCommand, detach_command,
        info_request, parse_startup_args, repo_command, setup_command, waku_background_command,
    };

    #[test]
    fn parse_startup_args_reads_pr_target() {
        let args = parse_startup_args(["rui", "https://github.com/Sixeight/rui/pull/123"]).unwrap();

        assert_eq!(
            args,
            StartupArgs {
                local_mode: false,
                logo_mode: false,
                pr_target: Some("https://github.com/Sixeight/rui/pull/123".to_string()),
                org: None,
            }
        );
    }

    #[test]
    fn parse_startup_args_reads_local_mode() {
        let args = parse_startup_args(["rui", "--local"]).unwrap();

        assert_eq!(
            args,
            StartupArgs {
                local_mode: true,
                logo_mode: false,
                pr_target: None,
                org: None,
            }
        );
    }

    #[test]
    fn parse_startup_args_reads_logo_mode() {
        let args = parse_startup_args(["rui", "--logo"]).unwrap();

        assert_eq!(
            args,
            StartupArgs {
                local_mode: false,
                logo_mode: true,
                pr_target: None,
                org: None,
            }
        );
    }

    #[test]
    fn parse_startup_args_reads_org() {
        for argv in [
            ["rui", "--org", "acme"].as_slice(),
            ["rui", "--org=acme"].as_slice(),
        ] {
            let args = parse_startup_args(argv.iter().copied()).unwrap();
            assert_eq!(args.org.as_deref(), Some("acme"));
            assert_eq!(args.pr_target, None);
        }
        let args = parse_startup_args(["rui", "--org", "acme", "api#12"]).unwrap();
        assert_eq!(args.org.as_deref(), Some("acme"));
        assert_eq!(args.pr_target.as_deref(), Some("api#12"));
    }

    #[test]
    fn parse_startup_args_rejects_org_without_owner_or_with_local() {
        assert!(parse_startup_args(["rui", "--org"]).is_err());
        assert!(parse_startup_args(["rui", "--org", "--local"]).is_err());
        assert!(parse_startup_args(["rui", "--org=acme", "--local"]).is_err());
    }

    #[test]
    fn parse_startup_args_rejects_logo_with_local_or_pr_target() {
        assert!(parse_startup_args(["rui", "--logo", "--local"]).is_err());
        assert!(parse_startup_args(["rui", "--logo", "#12"]).is_err());
    }

    #[test]
    fn parse_startup_args_rejects_local_with_pr_target() {
        let err = parse_startup_args(["rui", "--local", "#12"]).unwrap_err();

        assert!(
            err.to_string()
                .contains("--local cannot be combined with a PR URL or number")
        );
    }

    #[test]
    fn parse_startup_args_rejects_multiple_pr_targets() {
        let err = parse_startup_args(["rui", "#12", "#34"]).unwrap_err();

        assert!(
            err.to_string()
                .contains("expected at most one PR URL or number")
        );
    }

    #[test]
    fn info_flags_win_over_other_arguments() {
        for flag in ["--help", "-h"] {
            assert_eq!(info_request(["rui", "--local", flag]), Some(Info::Help));
            assert_eq!(info_request(["rui", "mcp", flag]), Some(Info::Help));
            assert_eq!(info_request(["rui", "events", flag]), Some(Info::Help));
            assert_eq!(info_request(["rui", "detach", flag]), Some(Info::Help));
        }
        for flag in ["--version", "-V"] {
            assert_eq!(info_request(["rui", "#12", flag]), Some(Info::Version));
        }
        assert_eq!(info_request(["rui", "--local"]), None);
    }

    #[test]
    fn help_lists_every_option() {
        for option in [
            "--local",
            "--logo",
            "--help",
            "--version",
            "doctor",
            "config init",
            "detach",
        ] {
            assert!(HELP.contains(option), "{option}");
        }
    }

    #[test]
    fn setup_subcommands_parse_doctor_and_config_init() {
        assert_eq!(
            setup_command(["rui", "doctor"]).unwrap().unwrap(),
            SetupCommand::Doctor
        );
        assert!(
            setup_command(["rui", "doctor", "--extra"])
                .unwrap()
                .is_err()
        );

        assert_eq!(
            setup_command(["rui", "config", "init"]).unwrap().unwrap(),
            SetupCommand::ConfigInit { force: false }
        );
        assert_eq!(
            setup_command(["rui", "config", "init", "--force"])
                .unwrap()
                .unwrap(),
            SetupCommand::ConfigInit { force: true }
        );
        assert!(setup_command(["rui", "config"]).unwrap().is_err());
        assert!(
            setup_command(["rui", "config", "init", "--unknown"])
                .unwrap()
                .is_err()
        );
        assert!(setup_command(["rui", "#12"]).is_none());
    }

    #[test]
    fn detach_subcommand_parses_optional_block_flag() {
        assert_eq!(detach_command(["rui", "detach"]).unwrap().unwrap(), None);
        assert_eq!(
            detach_command(["rui", "detach", "--block", "block:123"])
                .unwrap()
                .unwrap(),
            Some("block:123".to_string())
        );
        assert!(
            detach_command(["rui", "detach", "--block"])
                .unwrap()
                .is_err()
        );
        assert!(
            detach_command(["rui", "detach", "--unknown"])
                .unwrap()
                .is_err()
        );
        assert!(detach_command(["rui", "#12"]).is_none());
    }

    #[test]
    fn repo_subcommands_read_the_repository() {
        assert!(repo_command(["rui", "#12"]).is_none());
        for (name, command) in [("mcp", RepoCommand::Mcp), ("events", RepoCommand::Events)] {
            let (parsed, request) = repo_command(["rui", name, "--repo", "owner/repo"]).unwrap();
            assert_eq!(parsed, command);
            assert_eq!(request.unwrap(), ("owner".to_string(), "repo".to_string()));
            for args in [
                vec!["rui", name],
                vec!["rui", name, "--repo"],
                vec!["rui", name, "--repo", "owner"],
                vec!["rui", name, "--repo", "owner/repo", "extra"],
            ] {
                assert!(repo_command(args.clone()).unwrap().1.is_err(), "{args:?}");
            }
            assert!(HELP.contains(&format!("rui {name} --repo")), "{name}");
        }
    }

    #[test]
    fn parse_startup_args_rejects_web_options() {
        assert!(parse_startup_args(["rui", "--web"]).is_err());
        assert!(parse_startup_args(["rui", "--ui", "web"]).is_err());
    }

    #[test]
    fn waku_background_subcommands_parse_hooks_and_fetch_arguments() {
        assert_eq!(
            waku_background_command([
                "rui",
                "__background-hooks",
                "/tmp/wt",
                "--",
                "echo hi",
                "tool --help",
            ])
            .unwrap()
            .unwrap(),
            WakuBackgroundCommand::Hooks {
                worktree: std::path::PathBuf::from("/tmp/wt"),
                hooks: vec!["echo hi".to_string(), "tool --help".to_string()],
            }
        );
        assert_eq!(
            waku_background_command(["rui", "__background-fetch", "/tmp/repo", "/tmp/wt"])
                .unwrap()
                .unwrap(),
            WakuBackgroundCommand::Fetch {
                root: std::path::PathBuf::from("/tmp/repo"),
                worktree: std::path::PathBuf::from("/tmp/wt"),
                merge_ref: None,
            }
        );
        assert_eq!(
            waku_background_command([
                "rui",
                "__background-fetch",
                "/tmp/repo",
                "/tmp/wt",
                "origin/main",
            ])
            .unwrap()
            .unwrap(),
            WakuBackgroundCommand::Fetch {
                root: std::path::PathBuf::from("/tmp/repo"),
                worktree: std::path::PathBuf::from("/tmp/wt"),
                merge_ref: Some("origin/main".to_string()),
            }
        );
        assert!(
            waku_background_command(["rui", "__background-hooks"])
                .unwrap()
                .is_err()
        );
        assert!(waku_background_command(["rui", "#12"]).is_none());
    }
}
