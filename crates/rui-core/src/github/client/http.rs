use anyhow::{Context, Result};
use reqwest::{Method, blocking::Client};
use serde_json::Value;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

fn client() -> Result<&'static Client> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(60))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("Failed to build GitHub HTTP client: {error}"))
}

const GH_AUTH_TOKEN_DEADLINE: Duration = Duration::from_secs(10);

/// Largest GitHub API response body read into memory. GitHub itself refuses
/// diffs and blob contents far below this, so only a hostile or broken
/// response reaches it.
pub(super) const MAX_API_BODY_BYTES: u64 = 64 * 1024 * 1024;

fn format_gh_auth_failure(stderr: &str) -> String {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        "GitHub authentication failed. Run 'gh auth login' to authenticate with github.com."
            .to_string()
    } else {
        format!(
            "GitHub authentication failed: {trimmed}. Run 'gh auth login' to authenticate with github.com."
        )
    }
}

pub(super) fn auth_token(refresh: bool) -> Result<String> {
    static TOKEN: Mutex<Option<String>> = Mutex::new(None);
    cached_token(&TOKEN, refresh, || {
        let mut command = std::process::Command::new("gh");
        command.args(["auth", "token", "--hostname", "github.com"]);
        let output = output_with_deadline(command, GH_AUTH_TOKEN_DEADLINE).context(
            "Failed to read GitHub token with 'gh auth token'. Install GitHub CLI (https://cli.github.com/) and run 'gh auth login'",
        )?;
        if !output.status.success() {
            anyhow::bail!(
                "{}",
                format_gh_auth_failure(&String::from_utf8_lossy(&output.stderr))
            );
        }
        let token = String::from_utf8(output.stdout)?.trim().to_string();
        anyhow::ensure!(
            !token.is_empty(),
            "GitHub authentication token is empty. Run 'gh auth login' to authenticate with github.com."
        );
        Ok(token)
    })
}

/// The lock is released while `fetch` runs, so a slow `gh` never blocks
/// readers of an already cached token. Only a successful fetch is cached.
fn cached_token(
    cache: &Mutex<Option<String>>,
    refresh: bool,
    fetch: impl FnOnce() -> Result<String>,
) -> Result<String> {
    let lock = || {
        cache
            .lock()
            .map_err(|_| anyhow::anyhow!("GitHub token cache lock poisoned"))
    };
    {
        let mut cached = lock()?;
        if refresh {
            *cached = None;
        }
        if let Some(token) = cached.as_ref() {
            return Ok(token.clone());
        }
    }
    let token = fetch()?;
    *lock()? = Some(token.clone());
    Ok(token)
}

fn output_with_deadline(
    mut command: std::process::Command,
    deadline: Duration,
) -> Result<std::process::Output> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let started = std::time::Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Command did not finish within {deadline:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(child.wait_with_output()?)
}

/// Read at most `max` bytes, failing instead of buffering a larger body.
pub(super) fn read_capped(
    reader: impl std::io::Read,
    content_length: Option<u64>,
    max: u64,
) -> Result<Vec<u8>> {
    use std::io::Read;
    if let Some(length) = content_length {
        anyhow::ensure!(
            length <= max,
            "Response body is too large ({length} bytes, limit {max})"
        );
    }
    let mut body = Vec::new();
    reader.take(max + 1).read_to_end(&mut body)?;
    anyhow::ensure!(
        body.len() as u64 <= max,
        "Response body is too large (over {max} bytes)"
    );
    Ok(body)
}

pub(super) fn response_body_limited(
    response: reqwest::blocking::Response,
    max: u64,
) -> Result<Vec<u8>> {
    let status = response.status();
    let length = response.content_length();
    let body = read_capped(response, length, max)?;
    anyhow::ensure!(
        status.is_success(),
        "GitHub API failed (HTTP {status}): {}",
        String::from_utf8_lossy(&body)
    );
    Ok(body)
}

fn api_url(endpoint: &str) -> Result<String> {
    let url = reqwest::Url::parse(&format!(
        "https://api.github.com/{}",
        endpoint.trim_start_matches('/')
    ));
    let url = if endpoint.starts_with("https://") || endpoint.starts_with("http://") {
        reqwest::Url::parse(endpoint)
    } else {
        url
    }?;
    anyhow::ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("api.github.com")
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none(),
        "Untrusted GitHub API URL"
    );
    Ok(url.to_string())
}

pub(super) fn request_raw(
    method: Method,
    endpoint: &str,
    body: Option<&Value>,
    headers: &[(&str, &str)],
) -> Result<reqwest::blocking::Response> {
    send_with_auth(
        client()?,
        method,
        &api_url(endpoint)?,
        body,
        headers,
        auth_token,
    )
}

pub(super) fn request_raw_query(body: &Value) -> Result<reqwest::blocking::Response> {
    send_with_auth_retry(
        client()?,
        Method::POST,
        &api_url("graphql")?,
        Some(body),
        &[],
        auth_token,
        true,
    )
}

pub(super) fn response_body(response: reqwest::blocking::Response) -> Result<Vec<u8>> {
    response_body_limited(response, MAX_API_BODY_BYTES)
}

pub(super) fn request(method: Method, endpoint: &str, body: Option<&Value>) -> Result<Vec<u8>> {
    response_body(request_raw(method, endpoint, body, &[])?)
}

pub(super) fn graphql_mutation(query: &str) -> Result<Value> {
    let body = request(
        Method::POST,
        "graphql",
        Some(&serde_json::json!({"query": query, "variables": {}})),
    )?;
    validate_graphql_response(&body)
}

pub(super) fn graphql_query(query: &str) -> Result<Value> {
    graphql_query_variables(query, serde_json::json!({}))
}

pub(super) fn graphql_query_variables(query: &str, variables: Value) -> Result<Value> {
    let response = request_raw_query(&serde_json::json!({"query": query, "variables": variables}))?;
    validate_graphql_response(&response_body(response)?)
}

/// Parses GitHub-sourced JSON with every string value passed through
/// `strip_control_chars`, since titles, bodies, and names are author-controlled.
pub(super) fn parse_json<T: serde::de::DeserializeOwned>(
    body: impl AsRef<[u8]>,
) -> serde_json::Result<T> {
    fn strip(value: &mut Value) {
        match value {
            Value::String(s) => *s = crate::terminal_text::strip_control_chars(s),
            Value::Array(items) => items.iter_mut().for_each(strip),
            Value::Object(map) => map.values_mut().for_each(strip),
            _ => {}
        }
    }
    let mut value: Value = serde_json::from_slice(body.as_ref())?;
    strip(&mut value);
    serde_json::from_value(value)
}

pub(super) fn validate_graphql_response(body: &[u8]) -> Result<Value> {
    let json: Value = parse_json(body).context("Invalid GitHub GraphQL response")?;
    anyhow::ensure!(
        json["errors"]
            .as_array()
            .is_none_or(|errors| errors.is_empty()),
        "GitHub GraphQL failed: {}",
        json["errors"]
    );
    Ok(json)
}

pub(super) fn next_url(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers
        .get(reqwest::header::LINK)?
        .to_str()
        .ok()?
        .split(',')
        .find_map(|part| {
            let (url, params) = part.split_once('>')?;
            if params.contains("rel=\"next\"") || params.contains("rel=next") {
                Some(url.trim().strip_prefix('<')?.trim().to_string())
            } else {
                None
            }
        })
}

pub(super) fn array_pages(endpoint: &str) -> Result<Vec<Value>> {
    array_pages_with(endpoint, |endpoint| {
        request_raw(Method::GET, endpoint, None, &[])
    })
}

fn array_pages_with(
    endpoint: &str,
    mut get: impl FnMut(&str) -> Result<reqwest::blocking::Response>,
) -> Result<Vec<Value>> {
    let mut endpoint = endpoint.to_string();
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        anyhow::ensure!(
            seen.insert(endpoint.clone()),
            "GitHub pagination repeated a page"
        );
        let response = get(&endpoint)?;
        let next = next_url(response.headers());
        let page: Value = parse_json(response_body(response)?)?;
        match page {
            Value::Array(arr) => items.extend(arr),
            _ => anyhow::bail!("GitHub list response was not an array"),
        }
        match next {
            Some(next) => endpoint = next,
            None => break,
        }
    }
    Ok(items)
}

pub(super) fn download(endpoint: &str, max: u64) -> Result<Vec<u8>> {
    let response = request_raw(Method::GET, endpoint, None, &[])?;
    if !response.status().is_redirection() {
        return response_body_limited(response, max);
    }
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .context("GitHub download redirect had no location")?
        .to_str()?;
    let mut url = reqwest::Url::parse(location)?;
    for _ in 0..5 {
        anyhow::ensure!(
            url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
            "Invalid GitHub download redirect"
        );
        let response = client()?
            .get(url.clone())
            .header(reqwest::header::USER_AGENT, "rui")
            .send()?;
        if !response.status().is_redirection() {
            return response_body_limited(response, max);
        }
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .context("Download redirect had no location")?
            .to_str()?;
        url = url.join(location)?;
    }
    anyhow::bail!("Too many GitHub download redirects")
}

fn send_with_auth(
    client: &Client,
    method: Method,
    url: &str,
    body: Option<&Value>,
    headers: &[(&str, &str)],
    mut token: impl FnMut(bool) -> Result<String>,
) -> Result<reqwest::blocking::Response> {
    let retry_on_send_error = method == Method::GET;
    send_with_auth_retry(
        client,
        method,
        url,
        body,
        headers,
        &mut token,
        retry_on_send_error,
    )
}

fn send_with_auth_retry(
    client: &Client,
    method: Method,
    url: &str,
    body: Option<&Value>,
    headers: &[(&str, &str)],
    mut token: impl FnMut(bool) -> Result<String>,
    retry_on_send_error: bool,
) -> Result<reqwest::blocking::Response> {
    const MAX_ATTEMPTS: u32 = 3;
    const BASE_DELAY: Duration = Duration::from_millis(150);

    for refresh in [false, true] {
        let auth = token(refresh)?;
        for attempt in 0..MAX_ATTEMPTS {
            let mut request = client
                .request(method.clone(), url)
                .bearer_auth(&auth)
                .header(reqwest::header::USER_AGENT, "rui")
                .header("X-GitHub-Api-Version", "2026-03-10");
            if !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("accept"))
            {
                request = request.header(reqwest::header::ACCEPT, "application/vnd.github+json");
            }
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = match request.send() {
                Ok(response) => response,
                Err(error)
                    if retry_on_send_error
                        && attempt + 1 < MAX_ATTEMPTS
                        && retryable_read_error(&error) =>
                {
                    tracing::warn!(attempt = attempt + 1, %error, "retrying_github_read");
                    std::thread::sleep(BASE_DELAY * 2u32.pow(attempt));
                    continue;
                }
                Err(error) => return Err(error).context("Failed to send GitHub API request"),
            };
            if response.status() != reqwest::StatusCode::UNAUTHORIZED || refresh {
                return Ok(response);
            }
            break;
        }
    }
    unreachable!()
}

pub(super) fn retryable_read_error(error: &reqwest::Error) -> bool {
    !error.is_timeout() && (error.is_connect() || error.is_request())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::Duration;

    fn fixture(
        responses: Vec<(&'static str, &'static str, &'static str)>,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, headers, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                loop {
                    let size = stream.read(&mut buffer).unwrap();
                    assert!(size > 0);
                    request.extend_from_slice(&buffer[..size]);
                    if let Some(end) = request.windows(4).position(|p| p == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                        let length = headers
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .map(|l| l.parse::<usize>().unwrap())
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                requests.push(String::from_utf8(request).unwrap());
                write!(stream, "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            requests
        });
        (url, server)
    }

    fn client() -> Client {
        Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    #[test]
    fn http_retries_get_when_connection_closes_before_response() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = [0; 1024];
                let size = stream.read(&mut request).unwrap();
                assert!(String::from_utf8_lossy(&request[..size]).starts_with("GET / HTTP/1.1"));
                if attempt == 1 {
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
                }
            }
        });

        let response = send_with_auth(&client(), Method::GET, &url, None, &[], |_| {
            Ok("token".into())
        })
        .unwrap();
        assert_eq!(response.text().unwrap(), "ok");
        server.join().unwrap();
    }

    #[test]
    fn http_retries_graphql_read_after_connection_closes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = [0; 1024];
                let size = stream.read(&mut request).unwrap();
                assert!(String::from_utf8_lossy(&request[..size]).starts_with("POST / HTTP/1.1"));
                if attempt == 1 {
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
                }
            }
        });

        let body = serde_json::json!({"query": "query { viewer { login } }"});
        let response = send_with_auth_retry(
            &client(),
            Method::POST,
            &url,
            Some(&body),
            &[],
            |_| Ok("token".into()),
            true,
        )
        .unwrap();
        assert_eq!(response.text().unwrap(), "ok");
        server.join().unwrap();
    }

    #[test]
    fn http_does_not_retry_mutation_after_connection_closes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            drop(stream);
            listener.set_nonblocking(true).unwrap();
            std::thread::sleep(Duration::from_millis(500));
            assert!(
                matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
            );
        });

        let body = serde_json::json!({"query": "mutation { example }"});
        assert!(
            send_with_auth(&client(), Method::POST, &url, Some(&body), &[], |_| {
                Ok("token".into())
            })
            .is_err()
        );
        server.join().unwrap();
    }

    #[test]
    fn http_reauthenticates_once_on_401_and_preserves_mutation_body() {
        let (url, server) = fixture(vec![
            ("401 Unauthorized", "", "expired"),
            ("201 Created", "", "{}"),
        ]);
        let body = serde_json::json!({"body": "日本語\ncomment", "line": 42});
        let mut refreshes = Vec::new();
        let response = send_with_auth(&client(), Method::POST, &url, Some(&body), &[], |refresh| {
            refreshes.push(refresh);
            Ok(if refresh { "rotated" } else { "cached" }.into())
        })
        .unwrap();
        assert_eq!(response.status().as_u16(), 201);
        assert_eq!(refreshes, [false, true]);
        let requests = server.join().unwrap();
        assert!(requests[0].contains("authorization: Bearer cached"));
        assert!(requests[1].contains("authorization: Bearer rotated"));
        for request in requests {
            let (_, json) = request.split_once("\r\n\r\n").unwrap();
            assert_eq!(serde_json::from_str::<Value>(json).unwrap(), body);
            assert!(request.starts_with("POST / HTTP/1.1"));
        }
    }

    #[test]
    fn http_preserves_etag_304_and_does_not_refresh_on_403() {
        for status in ["304 Not Modified", "403 Forbidden"] {
            let (url, server) = fixture(vec![(status, "ETag: W/\"fixture\"\r\n", "")]);
            let response = send_with_auth(
                &client(),
                Method::GET,
                &url,
                None,
                &[("If-None-Match", "W/\"fixture\"")],
                |refresh| {
                    assert!(!refresh);
                    Ok("cached".into())
                },
            )
            .unwrap();
            assert_eq!(
                response.status().as_u16(),
                status[..3].parse::<u16>().unwrap()
            );
            assert_eq!(response.headers()["etag"], "W/\"fixture\"");
            assert!(server.join().unwrap()[0].contains("if-none-match: W/\"fixture\""));
        }
    }

    #[test]
    fn http_does_not_follow_redirects_with_credentials() {
        let (url, server) = fixture(vec![(
            "302 Found",
            "Location: https://example.com/asset\r\n",
            "",
        )]);
        let response = send_with_auth(&client(), Method::GET, &url, None, &[], |_| {
            Ok("cached".into())
        })
        .unwrap();
        assert_eq!(response.status().as_u16(), 302);
        assert_eq!(server.join().unwrap().len(), 1);
    }

    #[test]
    fn http_diff_accept_header_replaces_json_default() {
        let (url, server) = fixture(vec![("200 OK", "", "diff")]);
        send_with_auth(
            &client(),
            Method::GET,
            &url,
            None,
            &[("Accept", "application/vnd.github.v3.diff")],
            |_| Ok("cached".into()),
        )
        .unwrap();
        let requests = server.join().unwrap();
        let accept = requests[0]
            .lines()
            .filter(|line| line.starts_with("accept:"))
            .collect::<Vec<_>>();
        assert_eq!(accept, ["accept: application/vnd.github.v3.diff"]);
    }

    #[test]
    fn http_reauthentication_stops_after_second_401() {
        let (url, server) = fixture(vec![
            ("401 Unauthorized", "", "expired"),
            ("401 Unauthorized", "", "still expired"),
        ]);
        let response = send_with_auth(&client(), Method::GET, &url, None, &[], |_| {
            Ok("cached".into())
        })
        .unwrap();
        assert!(
            response_body(response)
                .unwrap_err()
                .to_string()
                .contains("401")
        );
        assert_eq!(server.join().unwrap().len(), 2);
    }

    #[test]
    fn http_merge_request_uses_put_and_preserves_conflict_details() {
        let (url, server) = fixture(vec![(
            "409 Conflict",
            "",
            r#"{"status":"pending","details":{"uuid":"fixture"}}"#,
        )]);
        let body = serde_json::json!({"merge_method": "squash", "merge_action": "direct_merge"});
        let response = send_with_auth(&client(), Method::PUT, &url, Some(&body), &[], |_| {
            Ok("cached".into())
        })
        .unwrap();
        let error = response_body(response).unwrap_err().to_string();
        assert!(error.contains("409"));
        assert!(error.contains("fixture"));
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("PUT / HTTP/1.1"));
        let (_, payload) = requests[0].split_once("\r\n\r\n").unwrap();
        assert_eq!(serde_json::from_str::<Value>(payload).unwrap(), body);
    }

    #[test]
    fn http_delete_accepts_success_without_json_body() {
        let (url, server) = fixture(vec![("204 No Content", "", "")]);
        let response = send_with_auth(&client(), Method::DELETE, &url, None, &[], |_| {
            Ok("cached".into())
        })
        .unwrap();
        assert!(response_body(response).unwrap().is_empty());
        assert!(server.join().unwrap()[0].starts_with("DELETE / HTTP/1.1"));
    }

    #[test]
    fn http_array_pages_keep_all_items_and_reject_partial_failure() {
        for second_status in ["200 OK", "403 Forbidden"] {
            let (url, server) = fixture(vec![
                (
                    "200 OK",
                    "Link: <https://api.github.com/next>; rel=\"next\"\r\n",
                    "[{\"id\":1}]",
                ),
                (second_status, "", "[{\"id\":2}]"),
            ]);
            let mut endpoints = Vec::new();
            let result = array_pages_with("repos/acme/rocket/pulls", |endpoint| {
                endpoints.push(endpoint.to_string());
                send_with_auth(&client(), Method::GET, &url, None, &[], |_| {
                    Ok("cached".into())
                })
            });
            assert_eq!(
                endpoints,
                ["repos/acme/rocket/pulls", "https://api.github.com/next"]
            );
            if second_status == "200 OK" {
                assert_eq!(
                    result.unwrap(),
                    vec![serde_json::json!({"id": 1}), serde_json::json!({"id": 2})]
                );
            } else {
                assert!(result.is_err());
            }
            assert_eq!(server.join().unwrap().len(), 2);
        }
    }

    #[test]
    fn read_capped_rejects_an_endless_body() {
        let error = read_capped(std::io::repeat(b'a'), None, 1024).unwrap_err();
        assert!(error.to_string().contains("1024"));
    }

    #[test]
    fn read_capped_accepts_a_body_at_the_limit() {
        assert_eq!(read_capped(&b"abcd"[..], Some(4), 4).unwrap(), b"abcd");
    }

    #[test]
    fn read_capped_rejects_declared_length_over_the_limit_without_reading() {
        struct Unread;
        impl Read for Unread {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                panic!("body was read")
            }
        }
        assert!(read_capped(Unread, Some(5), 4).is_err());
    }

    #[test]
    fn response_body_limited_rejects_an_oversized_response() {
        let (url, server) = fixture(vec![("200 OK", "", "abcdef")]);
        let response = send_with_auth(&client(), Method::GET, &url, None, &[], |_| {
            Ok("cached".into())
        })
        .unwrap();
        assert!(response_body_limited(response, 4).is_err());
        server.join().unwrap();
    }

    #[test]
    fn output_with_deadline_returns_output_of_a_finished_command() {
        let mut command = std::process::Command::new("echo");
        command.arg("token");
        let output = output_with_deadline(command, Duration::from_secs(5)).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"token\n");
    }

    #[test]
    fn output_with_deadline_kills_a_hung_command() {
        let pid_file = std::env::temp_dir().join(format!("rui-hung-gh-{}", std::process::id()));
        let mut command = std::process::Command::new("sh");
        command
            .arg("-c")
            .arg(format!("echo $$ > '{}'; exec sleep 30", pid_file.display()));
        let started = std::time::Instant::now();
        assert!(output_with_deadline(command, Duration::from_millis(300)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let _ = std::fs::remove_file(&pid_file);
        let alive = std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "hung child {pid} is still running");
    }

    #[test]
    fn cached_token_does_not_cache_failures() {
        let cache = Mutex::new(None);
        let mut calls = 0;
        assert!(
            cached_token(&cache, false, || {
                calls += 1;
                Err(anyhow::anyhow!("timed out"))
            })
            .is_err()
        );
        let token = cached_token(&cache, false, || {
            calls += 1;
            assert!(cache.try_lock().is_ok(), "cache lock held during fetch");
            Ok("token".into())
        });
        assert_eq!(token.unwrap(), "token");
        let token = cached_token(&cache, false, || {
            calls += 1;
            Ok("other".into())
        });
        assert_eq!(token.unwrap(), "token");
        assert_eq!(calls, 2);
        let token = cached_token(&cache, true, || {
            calls += 1;
            Ok("rotated".into())
        });
        assert_eq!(token.unwrap(), "rotated");
        assert_eq!(calls, 3);
    }

    #[test]
    fn http_api_urls_reject_foreign_hosts_and_credentials() {
        assert_eq!(
            api_url("repos/acme/rocket/pulls").unwrap(),
            "https://api.github.com/repos/acme/rocket/pulls"
        );
        for url in [
            "http://api.github.com/pulls",
            "https://api.github.com.evil.test/pulls",
            "https://example.com/pulls",
            "https://user@api.github.com/pulls",
            "https://api.github.com:8443/pulls",
        ] {
            assert!(api_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn graphql_response_strings_have_terminal_control_chars_neutralized() {
        let json = validate_graphql_response(
            br#"{"data":{"title":"a\u001b]52;c;SGVsbG8=\u0007","labels":[{"name":"\u009b2J"}],"body":"x\r\ny"}}"#,
        )
        .unwrap();

        assert_eq!(json["data"]["title"], "a\u{FFFD}]52;c;SGVsbG8=\u{FFFD}");
        assert_eq!(json["data"]["labels"][0]["name"], "\u{FFFD}2J");
        assert_eq!(json["data"]["body"], "x\ny");
    }

    #[test]
    fn parse_json_neutralizes_control_chars_in_rest_items() {
        let items: Vec<Value> = parse_json(r#"[{"body":"\u001b[31mred"}]"#).unwrap();

        assert_eq!(items[0]["body"], "\u{FFFD}[31mred");
    }

    #[test]
    fn gh_auth_failure_guides_user_to_gh_auth_login() {
        let with_stderr = format_gh_auth_failure("no oauth token found\n");
        assert!(with_stderr.contains("no oauth token found"));
        assert!(with_stderr.contains("gh auth login"));

        let empty_stderr = format_gh_auth_failure("   ");
        assert!(empty_stderr.contains("gh auth login"));
        assert!(!empty_stderr.contains(": ."));
    }

    #[test]
    #[ignore = "requires GitHub authentication and network access"]
    fn http_live_reads_pr_checks_comments_and_diff() {
        use super::super::{checks, comments, commits, fetch, pr_titles};
        let owner = "cli";
        let repo = "cli";
        let prs: Value = serde_json::from_slice(
            &request(
                Method::GET,
                &format!("repos/{owner}/{repo}/pulls?per_page=1"),
                None,
            )
            .unwrap(),
        )
        .unwrap();
        let number = prs[0]["number"].as_u64().unwrap();
        let pr = fetch::fetch_single_pr(owner, repo, number).unwrap();
        let result = checks::refresh_checks_with_rate_limit(&[checks::ChecksKey {
            owner: owner.into(),
            repo: repo.into(),
            number,
            draft: pr.draft,
            review_state: pr.review_state,
        }]);
        assert!(result.updates[0].is_some());
        assert_eq!(
            pr_titles::fetch_pr_titles(owner, repo, &[number])
                .unwrap()
                .len(),
            1
        );
        assert!(
            !commits::fetch_pr_commits(owner, repo, number)
                .unwrap()
                .is_empty()
        );
        super::super::diff::fetch_diff_files(owner, repo, number).unwrap();
        super::super::diff::fetch_diff_patch(owner, repo, number).unwrap();
        let endpoints = comments::comment_watch_endpoints(owner, repo, number);
        let comments::EtagCheckResult::Modified(update) = comments::check_etags(&endpoints, None)
        else {
            panic!("comment fetch failed")
        };
        comments::comments_from_etag_pages(owner, repo, number, &update.pages, &[]).unwrap();
        assert!(matches!(
            comments::check_etags(&endpoints, Some(&update.etag)),
            comments::EtagCheckResult::NotModified
        ));
    }
}
