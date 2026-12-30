use std::time::Duration;

use anyhow::{Context, Result};

#[cfg(test)]
thread_local! { pub(super) static GRAPHQL_BODY_PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn parse_graphql_response_body(body: &[u8]) -> serde_json::Result<serde_json::Value> {
    #[cfg(test)]
    GRAPHQL_BODY_PARSE_COUNT.with(|count| count.set(count.get() + 1));
    super::http::parse_json(body)
}
#[derive(Debug)]
pub(super) struct GraphqlResponse {
    pub(super) status: reqwest::StatusCode,
    pub(super) body: Vec<u8>,
    pub(super) parsed_body: serde_json::Result<serde_json::Value>,
}
impl GraphqlResponse {
    pub(super) fn new(status: reqwest::StatusCode, body: Vec<u8>) -> Self {
        let parsed_body = parse_graphql_response_body(&body);
        Self {
            status,
            body,
            parsed_body,
        }
    }
    pub(super) fn success(&self) -> bool {
        self.status.is_success()
            && self.parsed_body.as_ref().is_ok_and(|json| {
                json["errors"]
                    .as_array()
                    .is_none_or(|errors| errors.is_empty())
            })
    }
    /// Aliased batch queries answer the aliases that resolved and list the
    /// rest under `errors`.
    pub(super) fn has_data(&self) -> bool {
        self.status.is_success()
            && self
                .parsed_body
                .as_ref()
                .is_ok_and(|json| json["data"].is_object())
    }
    pub(super) fn into_json(self) -> Result<serde_json::Value> {
        Ok(self.parsed_body?)
    }
    pub(super) fn into_text_json(self, context: &'static str) -> Result<serde_json::Value> {
        if self.parsed_body.is_err() {
            String::from_utf8(self.body)?;
        }
        self.parsed_body.context(context)
    }
}

#[cfg(test)]
pub(super) fn graphql_request(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    token: &str,
    query: &str,
) -> reqwest::blocking::RequestBuilder {
    client
        .post(endpoint)
        .bearer_auth(token)
        .header(reqwest::header::USER_AGENT, "rui")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .json(&serde_json::json!({ "query": query }))
}

pub(super) fn should_retry_graphql_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 500 | 502 | 503 | 504)
}

pub(super) fn should_retry_graphql_response(output: &GraphqlResponse) -> bool {
    should_retry_graphql_status(output.status)
        || (output.status.is_success()
            && output
                .parsed_body
                .as_ref()
                .is_err_and(|error| error.is_eof()))
}

pub(super) fn run_graphql_query_once(query: &str) -> Result<GraphqlResponse> {
    let response = super::http::request_raw_query(&serde_json::json!({"query": query}))?;
    let status = response.status();
    let length = response.content_length();
    let body = super::http::read_capped(response, length, super::http::MAX_API_BODY_BYTES)?;
    Ok(GraphqlResponse::new(status, body))
}

#[cfg(test)]
pub(super) fn send_graphql_request(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    token: &str,
    query: &str,
) -> Result<GraphqlResponse> {
    let response = graphql_request(client, endpoint, token, query)
        .send()
        .context("Failed to send GitHub GraphQL request")?;
    let status = response.status();
    let body = response
        .bytes()
        .context("Failed to read GitHub GraphQL response")?
        .to_vec();
    Ok(GraphqlResponse::new(status, body))
}

pub(super) fn run_graphql_query(query: &str) -> Result<GraphqlResponse> {
    run_graphql_query_with(|| run_graphql_query_once(query))
}

pub(super) fn run_graphql_query_with(
    fetch: impl FnMut() -> Result<GraphqlResponse>,
) -> Result<GraphqlResponse> {
    run_graphql_query_accepting(fetch, GraphqlResponse::success)
}

pub(super) fn run_graphql_query_accepting(
    mut fetch: impl FnMut() -> Result<GraphqlResponse>,
    accept: impl Fn(&GraphqlResponse) -> bool,
) -> Result<GraphqlResponse> {
    const MAX_ATTEMPTS: u32 = 4;
    const BASE_DELAY: Duration = Duration::from_millis(300);

    for attempt in 0..MAX_ATTEMPTS {
        let output = fetch()?;
        if accept(&output) {
            return Ok(output);
        }
        let last_attempt = attempt + 1 == MAX_ATTEMPTS;
        if !last_attempt && should_retry_graphql_response(&output) {
            std::thread::sleep(BASE_DELAY * 2u32.pow(attempt));
            continue;
        }
        anyhow::bail!("{}", format_graphql_failure(&output));
    }
    unreachable!()
}

pub(super) fn should_retry_pr_list_page(output: &GraphqlResponse) -> bool {
    if should_retry_graphql_response(output) {
        return true;
    }
    let Ok(json) = &output.parsed_body else {
        return false;
    };
    json["errors"].as_array().is_some_and(|errors| {
        errors.iter().any(|error| {
            error["message"].as_str().is_some_and(|message| {
                message.contains("Resource limits for this query exceeded")
                    || message.contains("We couldn't respond to your request in time")
            })
        })
    })
}

pub(super) fn format_graphql_failure(output: &GraphqlResponse) -> String {
    let body = if output.body.iter().all(u8::is_ascii_whitespace) {
        "Empty response body".to_string()
    } else if output.status.is_success()
        && let Err(error) = &output.parsed_body
    {
        format!("Invalid JSON response: {error}")
    } else {
        compact_graphql_body(
            &String::from_utf8_lossy(&output.body),
            output.parsed_body.as_ref().ok(),
        )
    };
    format!(
        "GitHub GraphQL request failed\nHTTP {}\n{body}",
        output.status
    )
}

pub(super) fn compact_graphql_errors(output: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    output
        .trim()
        .lines()
        .filter(|line| seen.insert(line.strip_prefix("gh: ").unwrap_or(line).to_string()))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn compact_graphql_body(output: &str, json: Option<&serde_json::Value>) -> String {
    let output = output.trim();
    let Some(json) = json else {
        return output.to_string();
    };
    let Some(errors) = json.get("errors").and_then(serde_json::Value::as_array) else {
        return output.to_string();
    };
    let messages = errors
        .iter()
        .filter_map(|error| error.get("message").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    compact_graphql_errors(&messages)
}
