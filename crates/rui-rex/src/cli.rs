use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use rui_core::local::LocalDiffMode;
use rui_core::types::PrListScope;

use crate::lua_plugin::{default_rex_config_dir, install_plugin};
use crate::plugin::run_rex_plugin;
use crate::service::{
    CommentRequest, create_comment, load_local_diff, load_pr_diff, load_pr_list, repo_info,
    set_file_viewed, set_thread_resolved, submit_pr_review,
};

pub const HELP: &str = "\
Manage and serve the Rui Rex Block plugin (powered by rui-core)

Usage: rui rex-block <COMMAND> [OPTIONS]

Commands:
  plugin          Run as a native Rex Server 1.1+ executable block plugin
  install         Install the Rex plugin entry into Rex's config directory
  repo-info       Inspect the git repository and GitHub remote at --dir
  local-diff      Compute annotated local diff JSON via rui-core
  pr-list         Fetch GitHub pull request list JSON via rui-core
  pr-diff         Fetch annotated GitHub PR diff + comments JSON via rui-core
  comment         Post a line, file, reply, or PR comment on GitHub
  submit-review   Submit a GitHub PR review (APPROVE / COMMENT / REQUEST_CHANGES)
  toggle-viewed   Mark or unmark a PR file as viewed on GitHub
  resolve-thread  Resolve or unresolve a PR review thread on GitHub";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Plugin,
    Install {
        config_dir: Option<PathBuf>,
        binary: Option<PathBuf>,
        wire: bool,
    },
    RepoInfo {
        dir: Option<PathBuf>,
    },
    LocalDiff {
        dir: Option<PathBuf>,
        mode: LocalDiffMode,
        ignore_whitespace: bool,
    },
    PrList {
        dir: Option<PathBuf>,
        owner: Option<String>,
        repo: Option<String>,
        scope: PrListScope,
    },
    PrDiff {
        dir: Option<PathBuf>,
        owner: Option<String>,
        repo: Option<String>,
        number: u64,
        ignore_whitespace: bool,
    },
    Comment {
        dir: Option<PathBuf>,
        owner: Option<String>,
        repo: Option<String>,
        number: u64,
        body: String,
        commit_id: Option<String>,
        path: Option<String>,
        line: Option<u64>,
        side: String,
        reply_to: Option<u64>,
    },
    SubmitReview {
        dir: Option<PathBuf>,
        owner: Option<String>,
        repo: Option<String>,
        number: u64,
        event: String,
        commit_id: Option<String>,
        body: String,
    },
    ToggleViewed {
        pr_node_id: String,
        path: String,
        viewed: bool,
    },
    ResolveThread {
        thread_id: String,
        resolved: bool,
    },
}

fn next_value(args: &[String], index: &mut usize, flag: &str) -> Result<String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| anyhow!("missing value for {flag}"))
}

fn parse_bool(raw: &str, flag: &str) -> Result<bool> {
    match raw {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => bail!("invalid boolean for {flag}: {raw}"),
    }
}

pub fn parse_args<I>(args: I) -> Result<Command>
where
    I: IntoIterator,
    I::Item: Into<String>,
{
    let args: Vec<String> = args.into_iter().map(Into::into).collect();
    let Some(sub) = args.first().map(String::as_str) else {
        return Ok(Command::Help);
    };

    if matches!(sub, "-h" | "--help" | "help") {
        return Ok(Command::Help);
    }

    let rest = &args[1..];
    if rest.iter().any(|arg| arg == "-h" || arg == "--help") {
        return Ok(Command::Help);
    }

    match sub {
        "plugin" => {
            if !rest.is_empty() {
                bail!("unexpected arguments for plugin");
            }
            Ok(Command::Plugin)
        }
        "install" => {
            let mut config_dir = None;
            let mut binary = None;
            let mut wire = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--config-dir" => {
                        config_dir = Some(PathBuf::from(next_value(rest, &mut i, "--config-dir")?))
                    }
                    "--binary" => {
                        binary = Some(PathBuf::from(next_value(rest, &mut i, "--binary")?))
                    }
                    "--wire" => wire = true,
                    other => bail!("unknown option for install: {other}"),
                }
                i += 1;
            }
            Ok(Command::Install {
                config_dir,
                binary,
                wire,
            })
        }
        "repo-info" => {
            let mut dir = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--dir" => dir = Some(PathBuf::from(next_value(rest, &mut i, "--dir")?)),
                    other => bail!("unknown option for repo-info: {other}"),
                }
                i += 1;
            }
            Ok(Command::RepoInfo { dir })
        }
        "local-diff" => {
            let mut dir = None;
            let mut mode = LocalDiffMode::MainBranch;
            let mut ignore_whitespace = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--dir" => dir = Some(PathBuf::from(next_value(rest, &mut i, "--dir")?)),
                    "--mode" => {
                        let raw = next_value(rest, &mut i, "--mode")?;
                        mode = match raw.as_str() {
                            "main" | "branch" => LocalDiffMode::MainBranch,
                            "uncommitted" | "working" => LocalDiffMode::Uncommitted,
                            _ => bail!("invalid --mode '{raw}' (expected main or uncommitted)"),
                        };
                    }
                    "--ignore-whitespace" => ignore_whitespace = true,
                    other => bail!("unknown option for local-diff: {other}"),
                }
                i += 1;
            }
            Ok(Command::LocalDiff {
                dir,
                mode,
                ignore_whitespace,
            })
        }
        "pr-list" => {
            let mut dir = None;
            let mut owner = None;
            let mut repo = None;
            let mut scope = PrListScope::Involved;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--dir" => dir = Some(PathBuf::from(next_value(rest, &mut i, "--dir")?)),
                    "--owner" => owner = Some(next_value(rest, &mut i, "--owner")?),
                    "--repo" => repo = Some(next_value(rest, &mut i, "--repo")?),
                    "--scope" => {
                        let raw = next_value(rest, &mut i, "--scope")?;
                        scope = match raw.as_str() {
                            "involved" => PrListScope::Involved,
                            "all" | "all_open" => PrListScope::AllOpen,
                            "mine" => PrListScope::Mine,
                            _ => bail!(
                                "invalid --scope '{raw}' (expected involved, all_open, or mine)"
                            ),
                        };
                    }
                    other => bail!("unknown option for pr-list: {other}"),
                }
                i += 1;
            }
            Ok(Command::PrList {
                dir,
                owner,
                repo,
                scope,
            })
        }
        "pr-diff" => {
            let mut dir = None;
            let mut owner = None;
            let mut repo = None;
            let mut number = None;
            let mut ignore_whitespace = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--dir" => dir = Some(PathBuf::from(next_value(rest, &mut i, "--dir")?)),
                    "--owner" => owner = Some(next_value(rest, &mut i, "--owner")?),
                    "--repo" => repo = Some(next_value(rest, &mut i, "--repo")?),
                    "--number" => {
                        let raw = next_value(rest, &mut i, "--number")?;
                        number = Some(
                            raw.parse::<u64>()
                                .map_err(|_| anyhow!("invalid --number: {raw}"))?,
                        );
                    }
                    "--ignore-whitespace" => ignore_whitespace = true,
                    other => bail!("unknown option for pr-diff: {other}"),
                }
                i += 1;
            }
            let number = number.ok_or_else(|| anyhow!("missing required option --number"))?;
            Ok(Command::PrDiff {
                dir,
                owner,
                repo,
                number,
                ignore_whitespace,
            })
        }
        "comment" => {
            let mut dir = None;
            let mut owner = None;
            let mut repo = None;
            let mut number = None;
            let mut body = None;
            let mut commit_id = None;
            let mut path = None;
            let mut line = None;
            let mut side = "RIGHT".to_string();
            let mut reply_to = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--dir" => dir = Some(PathBuf::from(next_value(rest, &mut i, "--dir")?)),
                    "--owner" => owner = Some(next_value(rest, &mut i, "--owner")?),
                    "--repo" => repo = Some(next_value(rest, &mut i, "--repo")?),
                    "--number" => {
                        let raw = next_value(rest, &mut i, "--number")?;
                        number = Some(
                            raw.parse::<u64>()
                                .map_err(|_| anyhow!("invalid --number: {raw}"))?,
                        );
                    }
                    "--body" => body = Some(next_value(rest, &mut i, "--body")?),
                    "--commit-id" => commit_id = Some(next_value(rest, &mut i, "--commit-id")?),
                    "--path" => path = Some(next_value(rest, &mut i, "--path")?),
                    "--line" => {
                        let raw = next_value(rest, &mut i, "--line")?;
                        line = Some(
                            raw.parse::<u64>()
                                .map_err(|_| anyhow!("invalid --line: {raw}"))?,
                        );
                    }
                    "--side" => side = next_value(rest, &mut i, "--side")?,
                    "--reply-to" => {
                        let raw = next_value(rest, &mut i, "--reply-to")?;
                        reply_to = Some(
                            raw.parse::<u64>()
                                .map_err(|_| anyhow!("invalid --reply-to: {raw}"))?,
                        );
                    }
                    other => bail!("unknown option for comment: {other}"),
                }
                i += 1;
            }
            Ok(Command::Comment {
                dir,
                owner,
                repo,
                number: number.ok_or_else(|| anyhow!("missing required option --number"))?,
                body: body.ok_or_else(|| anyhow!("missing required option --body"))?,
                commit_id,
                path,
                line,
                side,
                reply_to,
            })
        }
        "submit-review" => {
            let mut dir = None;
            let mut owner = None;
            let mut repo = None;
            let mut number = None;
            let mut event = None;
            let mut commit_id = None;
            let mut body = String::new();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--dir" => dir = Some(PathBuf::from(next_value(rest, &mut i, "--dir")?)),
                    "--owner" => owner = Some(next_value(rest, &mut i, "--owner")?),
                    "--repo" => repo = Some(next_value(rest, &mut i, "--repo")?),
                    "--number" => {
                        let raw = next_value(rest, &mut i, "--number")?;
                        number = Some(
                            raw.parse::<u64>()
                                .map_err(|_| anyhow!("invalid --number: {raw}"))?,
                        );
                    }
                    "--event" => event = Some(next_value(rest, &mut i, "--event")?),
                    "--commit-id" => commit_id = Some(next_value(rest, &mut i, "--commit-id")?),
                    "--body" => body = next_value(rest, &mut i, "--body")?,
                    other => bail!("unknown option for submit-review: {other}"),
                }
                i += 1;
            }
            Ok(Command::SubmitReview {
                dir,
                owner,
                repo,
                number: number.ok_or_else(|| anyhow!("missing required option --number"))?,
                event: event.ok_or_else(|| anyhow!("missing required option --event"))?,
                commit_id,
                body,
            })
        }
        "toggle-viewed" => {
            let mut pr_node_id = None;
            let mut path = None;
            let mut viewed = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--pr-node-id" => pr_node_id = Some(next_value(rest, &mut i, "--pr-node-id")?),
                    "--path" => path = Some(next_value(rest, &mut i, "--path")?),
                    "--viewed" => {
                        let raw = next_value(rest, &mut i, "--viewed")?;
                        viewed = Some(parse_bool(&raw, "--viewed")?);
                    }
                    other => bail!("unknown option for toggle-viewed: {other}"),
                }
                i += 1;
            }
            Ok(Command::ToggleViewed {
                pr_node_id: pr_node_id
                    .ok_or_else(|| anyhow!("missing required option --pr-node-id"))?,
                path: path.ok_or_else(|| anyhow!("missing required option --path"))?,
                viewed: viewed.ok_or_else(|| anyhow!("missing required option --viewed"))?,
            })
        }
        "resolve-thread" => {
            let mut thread_id = None;
            let mut resolved = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--thread-id" => thread_id = Some(next_value(rest, &mut i, "--thread-id")?),
                    "--resolved" => {
                        let raw = next_value(rest, &mut i, "--resolved")?;
                        resolved = Some(parse_bool(&raw, "--resolved")?);
                    }
                    other => bail!("unknown option for resolve-thread: {other}"),
                }
                i += 1;
            }
            Ok(Command::ResolveThread {
                thread_id: thread_id
                    .ok_or_else(|| anyhow!("missing required option --thread-id"))?,
                resolved: resolved.ok_or_else(|| anyhow!("missing required option --resolved"))?,
            })
        }
        other => bail!("unknown rex-block command: {other}"),
    }
}

pub fn run(command: Command) -> Result<()> {
    match command {
        Command::Help => {
            println!("{HELP}");
            Ok(())
        }
        Command::Plugin => run_rex_plugin(),
        Command::Install {
            config_dir,
            binary,
            wire,
        } => {
            let dir = match config_dir {
                Some(dir) => dir,
                None => default_rex_config_dir()?,
            };
            let current_exe = binary.or_else(|| std::env::current_exe().ok());
            let resp = install_plugin(&dir, current_exe.as_deref(), wire)?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        Command::RepoInfo { dir } => {
            let resp = repo_info(dir.as_deref())?;
            println!("{}", serde_json::to_string(&resp)?);
            Ok(())
        }
        Command::LocalDiff {
            dir,
            mode,
            ignore_whitespace,
        } => {
            let resp = load_local_diff(dir.as_deref(), mode, ignore_whitespace)?;
            println!("{}", serde_json::to_string(&resp)?);
            Ok(())
        }
        Command::PrList {
            dir,
            owner,
            repo,
            scope,
        } => {
            let resp = load_pr_list(dir.as_deref(), owner.as_deref(), repo.as_deref(), scope)?;
            println!("{}", serde_json::to_string(&resp)?);
            Ok(())
        }
        Command::PrDiff {
            dir,
            owner,
            repo,
            number,
            ignore_whitespace,
        } => {
            let resp = load_pr_diff(
                dir.as_deref(),
                owner.as_deref(),
                repo.as_deref(),
                number,
                ignore_whitespace,
            )?;
            println!("{}", serde_json::to_string(&resp)?);
            Ok(())
        }
        Command::Comment {
            dir,
            owner,
            repo,
            number,
            body,
            commit_id,
            path,
            line,
            side,
            reply_to,
        } => {
            let resp = create_comment(CommentRequest {
                dir: dir.as_deref(),
                owner: owner.as_deref(),
                repo: repo.as_deref(),
                number,
                body: &body,
                commit_id: commit_id.as_deref(),
                path: path.as_deref(),
                line,
                side: &side,
                reply_to,
            })?;
            println!("{}", serde_json::to_string(&resp)?);
            Ok(())
        }
        Command::SubmitReview {
            dir,
            owner,
            repo,
            number,
            event,
            commit_id,
            body,
        } => {
            let resp = submit_pr_review(
                dir.as_deref(),
                owner.as_deref(),
                repo.as_deref(),
                number,
                &event,
                commit_id.as_deref(),
                &body,
            )?;
            println!("{}", serde_json::to_string(&resp)?);
            Ok(())
        }
        Command::ToggleViewed {
            pr_node_id,
            path,
            viewed,
        } => {
            let resp = set_file_viewed(&pr_node_id, &path, viewed)?;
            println!("{}", serde_json::to_string(&resp)?);
            Ok(())
        }
        Command::ResolveThread {
            thread_id,
            resolved,
        } => {
            let resp = set_thread_resolved(&thread_id, resolved)?;
            println!("{}", serde_json::to_string(&resp)?);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_handles_local_diff_and_pr_diff_options() {
        assert_eq!(
            parse_args([
                "local-diff",
                "--dir",
                "/tmp/repo",
                "--mode",
                "uncommitted",
                "--ignore-whitespace",
            ])
            .unwrap(),
            Command::LocalDiff {
                dir: Some(PathBuf::from("/tmp/repo")),
                mode: LocalDiffMode::Uncommitted,
                ignore_whitespace: true,
            }
        );

        assert_eq!(
            parse_args([
                "pr-diff", "--owner", "Sixeight", "--repo", "rui", "--number", "42",
            ])
            .unwrap(),
            Command::PrDiff {
                dir: None,
                owner: Some("Sixeight".to_string()),
                repo: Some("rui".to_string()),
                number: 42,
                ignore_whitespace: false,
            }
        );
    }

    #[test]
    fn parse_args_handles_install_and_review_actions() {
        assert_eq!(
            parse_args(["install", "--config-dir", "/tmp/rex", "--wire"]).unwrap(),
            Command::Install {
                config_dir: Some(PathBuf::from("/tmp/rex")),
                binary: None,
                wire: true,
            }
        );

        assert_eq!(
            parse_args([
                "comment",
                "--number",
                "7",
                "--path",
                "src/lib.rs",
                "--line",
                "12",
                "--side",
                "RIGHT",
                "--body",
                "LGTM",
            ])
            .unwrap(),
            Command::Comment {
                dir: None,
                owner: None,
                repo: None,
                number: 7,
                body: "LGTM".to_string(),
                commit_id: None,
                path: Some("src/lib.rs".to_string()),
                line: Some(12),
                side: "RIGHT".to_string(),
                reply_to: None,
            }
        );

        assert!(parse_args(["pr-diff"]).is_err());
        assert!(parse_args(["unknown"]).is_err());
    }
}
