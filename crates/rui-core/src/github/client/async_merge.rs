use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;

pub(super) fn merge_pr_now(owner: &str, repo: &str, number: u64, method: &str) -> Result<()> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}/merge-async");
    let body = serde_json::json!({
        "merge_method": method,
        "merge_action": "direct_merge",
    });
    let initial = request_merge_api(&endpoint, Some(&body))?;
    wait_for_merge(initial, &endpoint, 120, |poll_endpoint| {
        std::thread::sleep(Duration::from_secs(1));
        request_merge_api(poll_endpoint, None)
    })
}

fn request_merge_api(endpoint: &str, body: Option<&Value>) -> Result<Value> {
    let bytes = super::http::request(
        if body.is_some() {
            reqwest::Method::PUT
        } else {
            reqwest::Method::GET
        },
        endpoint,
        body,
    )?;
    super::http::parse_json(&bytes).context("Invalid async merge response")
}

fn wait_for_merge(
    mut response: Value,
    endpoint: &str,
    poll_limit: usize,
    mut poll: impl FnMut(&str) -> Result<Value>,
) -> Result<()> {
    let mut poll_endpoint = None;
    for attempt in 0..=poll_limit {
        match response["status"].as_str() {
            Some("merged") => return Ok(()),
            Some("failed") => anyhow::bail!(
                "{}",
                response["details"]["message"]
                    .as_str()
                    .unwrap_or("Async merge failed")
            ),
            Some("enqueued") => anyhow::bail!("PR is queued, not merged"),
            Some("pending") => {
                if poll_endpoint.is_none() {
                    let uuid = response["details"]["uuid"]
                        .as_str()
                        .filter(|uuid| {
                            uuid.len() == 36
                                && uuid.chars().enumerate().all(|(i, c)| {
                                    if matches!(i, 8 | 13 | 18 | 23) {
                                        c == '-'
                                    } else {
                                        c.is_ascii_hexdigit()
                                    }
                                })
                        })
                        .context("Invalid or missing async merge UUID")?;
                    poll_endpoint = Some(format!("{endpoint}/{uuid}"));
                }
                let poll_endpoint = poll_endpoint
                    .as_deref()
                    .context("Missing async merge endpoint")?;
                if attempt == poll_limit {
                    anyhow::bail!(
                        "Merge is still pending; check with `gh api {poll_endpoint}` before retrying"
                    );
                }
                response = poll(poll_endpoint).with_context(|| format!(
                    "Merge completion is unknown; check with `gh api {poll_endpoint}` before retrying"
                ))?;
            }
            _ => anyhow::bail!("Invalid async merge status: {}", response["status"]),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ENDPOINT: &str = "repos/owner/repo/pulls/42/merge-async";
    const UUID: &str = "630b9d5e-3f2a-4f7e-8b0c-2d5f9a8c1e42";

    fn pending() -> Value {
        json!({"status": "pending", "details": {"uuid": UUID}})
    }

    #[test]
    fn async_merge_waits_for_completion_using_the_request_uuid() {
        let mut calls = 0;
        wait_for_merge(pending(), ENDPOINT, 3, |endpoint| {
            assert_eq!(endpoint, format!("{ENDPOINT}/{UUID}"));
            calls += 1;
            Ok(if calls == 1 {
                pending()
            } else {
                json!({"status": "merged"})
            })
        })
        .unwrap();
        assert_eq!(calls, 2);
    }

    #[test]
    fn async_merge_already_merged_does_not_poll() {
        wait_for_merge(json!({"status": "merged"}), ENDPOINT, 3, |_| {
            panic!("already merged")
        })
        .unwrap();
    }

    #[test]
    fn async_merge_reports_background_failure() {
        let error = wait_for_merge(pending(), ENDPOINT, 3, |_| {
            Ok(json!({"status": "failed", "details": {"message": "Required checks failed"}}))
        })
        .unwrap_err();
        assert!(error.to_string().contains("Required checks failed"));
    }

    #[test]
    fn async_merge_queue_acceptance_is_not_merge_completion() {
        let error = wait_for_merge(json!({"status": "enqueued"}), ENDPOINT, 3, |_| {
            panic!("queue acceptance is terminal")
        })
        .unwrap_err();
        assert!(error.to_string().contains("not merged"));
    }

    #[test]
    fn async_merge_pending_without_uuid_and_unknown_status_fail_closed() {
        for response in [
            json!({"status": "pending"}),
            json!({"status": "pending", "details": {"uuid": "../other"}}),
            json!({"status": "unexpected"}),
            json!({}),
        ] {
            assert!(wait_for_merge(response, ENDPOINT, 3, |_| panic!("invalid response")).is_err());
        }
    }

    #[test]
    fn async_merge_poll_limit_reports_request_and_does_not_claim_failure() {
        let mut calls = 0;
        let error = wait_for_merge(pending(), ENDPOINT, 2, |_| {
            calls += 1;
            Ok(pending())
        })
        .unwrap_err();
        assert_eq!(calls, 2);
        assert!(error.to_string().contains(UUID));
        assert!(error.to_string().contains("still pending"));
    }

    #[test]
    fn async_merge_poll_error_preserves_request_for_manual_status_check() {
        let error = wait_for_merge(pending(), ENDPOINT, 3, |_| {
            anyhow::bail!("network unavailable")
        })
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains(UUID));
        assert!(message.contains("network unavailable"));
    }
}
