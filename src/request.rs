use anyhow::{Context, Result};
use rui_core::requests::{
    PrRequest, REQUEST_KINDS, load_requests, now_rfc3339, parse_pr_reference, remove_request,
    requests_path, update_requests, upsert_request,
};

pub const USAGE: &str = "\
usage: rui request add PR [--kind merge|approve|review] [--from NAME] [--note TEXT]
       rui request done PR
       rui request list [--json]

PR is a pull request URL or OWNER/REPO#NUMBER.";

#[derive(Debug, PartialEq, Eq)]
pub enum RequestCommand {
    Add {
        pr: (String, String, u64),
        kind: String,
        from: String,
        note: String,
    },
    Done {
        pr: (String, String, u64),
    },
    List {
        json: bool,
    },
}

pub fn request_command<I>(args: I) -> Option<Result<RequestCommand>>
where
    I: IntoIterator,
    I::Item: Into<String>,
{
    let args: Vec<String> = args.into_iter().skip(1).map(Into::into).collect();
    if args.first().map(String::as_str) != Some("request") {
        return None;
    }
    Some(parse(&args[1..]))
}

fn parse_pr(input: Option<&String>) -> Result<(String, String, u64)> {
    input
        .and_then(|input| parse_pr_reference(input))
        .with_context(|| format!("expected a PR URL or OWNER/REPO#NUMBER\n{USAGE}"))
}

fn parse(args: &[String]) -> Result<RequestCommand> {
    match args.first().map(String::as_str) {
        Some("add") => {
            let pr = parse_pr(args.get(1))?;
            let mut kind = "merge".to_string();
            let mut from = String::new();
            let mut note = String::new();
            let mut rest = args[2..].iter();
            while let Some(flag) = rest.next() {
                let mut value = || {
                    rest.next()
                        .cloned()
                        .with_context(|| format!("{flag} expects a value\n{USAGE}"))
                };
                match flag.as_str() {
                    "--kind" => kind = value()?,
                    "--from" => from = value()?,
                    "--note" => note = value()?,
                    _ => anyhow::bail!("unknown option: {flag}\n{USAGE}"),
                }
            }
            anyhow::ensure!(
                REQUEST_KINDS.contains(&kind.as_str()),
                "--kind must be one of {}",
                REQUEST_KINDS.join(", ")
            );
            Ok(RequestCommand::Add {
                pr,
                kind,
                from,
                note,
            })
        }
        Some("done") if args.len() == 2 => Ok(RequestCommand::Done {
            pr: parse_pr(args.get(1))?,
        }),
        Some("list") => match &args[1..] {
            [] => Ok(RequestCommand::List { json: false }),
            [flag] if flag == "--json" => Ok(RequestCommand::List { json: true }),
            _ => anyhow::bail!("{USAGE}"),
        },
        _ => anyhow::bail!("{USAGE}"),
    }
}

pub fn run(command: RequestCommand) -> Result<()> {
    let path = requests_path().context("cannot resolve the rui state directory")?;
    match command {
        RequestCommand::Add {
            pr: (owner, repo, number),
            kind,
            from,
            note,
        } => {
            let request = PrRequest {
                owner,
                repo,
                number,
                kind,
                from,
                note,
                requested_at: now_rfc3339(),
            };
            let url = request.url();
            update_requests(&path, |requests| upsert_request(requests, request))?;
            println!("requested {url}");
        }
        RequestCommand::Done {
            pr: (owner, repo, number),
        } => {
            let removed = update_requests(&path, |requests| {
                remove_request(requests, &owner, &repo, number)
            })?;
            let state = if removed { "cleared" } else { "no request for" };
            println!("{state} https://github.com/{owner}/{repo}/pull/{number}");
        }
        RequestCommand::List { json } => {
            let requests = load_requests();
            if json {
                println!("{}", serde_json::to_string_pretty(&requests)?);
            } else if requests.is_empty() {
                println!("no requests");
            } else {
                for request in requests {
                    let from = if request.from.is_empty() {
                        String::new()
                    } else {
                        format!(" from {}", request.from)
                    };
                    println!("{} {}{from}", request.kind, request.url());
                    if !request.note.is_empty() {
                        println!("    {}", request.note.replace('\n', "\n    "));
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<RequestCommand> {
        request_command(std::iter::once("rui").chain(args.iter().copied())).unwrap()
    }

    #[test]
    fn add_reads_kind_from_and_note() {
        assert_eq!(
            parse_args(&[
                "request",
                "add",
                "https://github.com/acme/api/pull/7",
                "--kind",
                "approve",
                "--from",
                "commander",
                "--note",
                "check the migration",
            ])
            .unwrap(),
            RequestCommand::Add {
                pr: ("acme".into(), "api".into(), 7),
                kind: "approve".into(),
                from: "commander".into(),
                note: "check the migration".into(),
            }
        );
    }

    #[test]
    fn add_defaults_to_merge_and_rejects_unknown_kinds() {
        let RequestCommand::Add { kind, .. } =
            parse_args(&["request", "add", "acme/api#7"]).unwrap()
        else {
            panic!("expected add");
        };
        assert_eq!(kind, "merge");
        assert!(parse_args(&["request", "add", "acme/api#7", "--kind", "ship"]).is_err());
        assert!(parse_args(&["request", "add", "acme/api#7", "--note"]).is_err());
        assert!(parse_args(&["request", "add", "7"]).is_err());
    }

    #[test]
    fn done_and_list_parse() {
        assert_eq!(
            parse_args(&["request", "done", "acme/api#7"]).unwrap(),
            RequestCommand::Done {
                pr: ("acme".into(), "api".into(), 7)
            }
        );
        assert_eq!(
            parse_args(&["request", "list", "--json"]).unwrap(),
            RequestCommand::List { json: true }
        );
        assert!(parse_args(&["request"]).is_err());
        assert!(request_command(["rui", "doctor"]).is_none());
    }
}
