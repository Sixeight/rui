use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result};

/// Fetch file content from a GitHub blob URL and return the requested line range.
///
/// URL format: `https://github.com/{owner}/{repo}/blob/{ref}/{path}#L{start}(-L{end})`
#[tracing::instrument(skip_all)]
pub fn fetch_blob_content(blob_url: &str) -> Result<Vec<String>> {
    let info = crate::blob_url::parse_blob_url(blob_url)
        .ok_or_else(|| anyhow::anyhow!("invalid blob URL: {blob_url}"))?;

    let endpoint = format!(
        "repos/{}/{}/contents/{}?ref={}",
        info.owner, info.repo, info.path, info.git_ref
    );
    let output = super::http::request(reqwest::Method::GET, &endpoint, None)?;
    let json: serde_json::Value = serde_json::from_slice(&output)?;
    let encoded = json["content"]
        .as_str()
        .context("GitHub blob content missing")?;
    let clean: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&clean)
        .context("Failed to decode base64 blob content")?;
    let content = String::from_utf8(decoded)?;
    Ok(select_lines(&content, info.start_line, info.end_line))
}

/// Lines `start_line..=end_line` (1-based) of `content`.
pub(super) fn select_lines(content: &str, start_line: u64, end_line: Option<u64>) -> Vec<String> {
    let all_lines: Vec<&str> = content.lines().collect();
    let start = (start_line as usize).saturating_sub(1);
    let end = end_line.map_or(start + 1, |e| e as usize);
    let end = end.min(all_lines.len());

    all_lines
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .map(|s| crate::terminal_text::strip_control_chars(s))
        .collect()
}

/// Result of downloading a remote media URL for the conversation panel.
pub enum RemoteMedia {
    Image(Vec<u8>),
    /// Content-Type was video/* — caller should show a placeholder only.
    Video,
}

fn github_auth_token() -> Option<String> {
    super::http::auth_token(false).ok()
}

/// Largest media body worth downloading and decoding. A decoded image is held
/// at full resolution in memory, so an oversized attachment costs far more
/// than the bytes on the wire.
pub(super) const MAX_MEDIA_BYTES: u64 = 16 * 1024 * 1024;

/// Download an image (or detect video) from a URL, authenticating with `gh` when possible.
#[tracing::instrument(skip_all)]
pub fn fetch_remote_media(url: &str, repo_context: Option<(&str, &str)>) -> Result<RemoteMedia> {
    let resolved_url = resolve_github_relative_media_url(url, repo_context);
    let url = resolved_url.as_deref().unwrap_or(url);
    check_media_url(url)?;
    let client = media_client()?;

    let mut is_primary = true;
    fetch_media_with_fallback(
        url,
        repo_context,
        |target| {
            if !is_primary {
                check_media_url(target)?;
            }
            is_primary = false;
            fetch_media_url(client, target)
        },
        |attachment_url| {
            let repo_context = repo_context
                .ok_or_else(|| anyhow::anyhow!("repository context required for attachment"))?;
            let rendered = render_github_markdown(attachment_url, repo_context)?;
            extract_signed_attachment_url(&rendered, attachment_url)
                .ok_or_else(|| anyhow::anyhow!("GitHub did not return a signed attachment URL"))
        },
    )
}

pub(super) fn fetch_media_with_fallback<F, R>(
    url: &str,
    repo_context: Option<(&str, &str)>,
    mut fetch: F,
    mut resolve_signed_attachment: R,
) -> Result<RemoteMedia>
where
    F: FnMut(&str) -> Result<RemoteMedia>,
    R: FnMut(&str) -> Result<String>,
{
    match fetch(url) {
        Ok(media) => Ok(media),
        Err(error) => {
            if !should_resolve_github_attachment(&error) {
                return Err(error);
            }
            if let Some(raw_url) = github_raw_file_url(url) {
                return fetch(&raw_url);
            }
            if github_attachment_asset_id(url).is_none() || repo_context.is_none() {
                return Err(error);
            }
            let signed_url = resolve_signed_attachment(url)?;

            // The signed URL is short lived. Resolve it inside this image
            // fetch, consume it immediately, and never include it in errors.
            fetch(&signed_url)
        }
    }
}

fn media_client() -> Result<&'static reqwest::blocking::Client> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                // The budget covers the redirect chain and the whole body; a tight one
                // turns a slow moment on a multi-megabyte screenshot into a failure.
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(60))
                .dns_resolver(std::sync::Arc::new(PublicOnlyResolver))
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() >= 10 {
                        attempt.error("too many redirects")
                    } else if let Err(error) = check_media_target(attempt.url()) {
                        attempt.error(error.to_string())
                    } else {
                        attempt.follow()
                    }
                }))
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("Failed to build HTTP client for media fetch: {error}"))
}

/// Whether a media fetch may connect to `ip`. Image URLs come from PR
/// comments, so loopback, LAN, link-local (cloud metadata) and other
/// non-global ranges are refused.
pub(super) fn is_public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(a == 0
                || v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_documentation()
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (b & 0xfe) == 18)
                || a >= 224)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            let embedded = |high: u16, low: u16| {
                is_public_ip(IpAddr::V4(Ipv4Addr::new(
                    (high >> 8) as u8,
                    high as u8,
                    (low >> 8) as u8,
                    low as u8,
                )))
            };
            match s {
                // NAT64 well-known prefix carries an IPv4 address in the low 32 bits.
                [0x64, 0xff9b, 0, 0, 0, 0, high, low] => embedded(high, low),
                // 6to4 carries one in bits 16..48.
                [0x2002, high, low, ..] => embedded(high, low),
                // Teredo and other IETF assignments, and documentation.
                [0x2001, second, ..] if second < 0x200 || second == 0xdb8 => false,
                // Only global unicast (2000::/3) is reachable on the internet.
                [first, ..] => first & 0xe000 == 0x2000,
            }
        }
    }
}

/// Media is fetched only over https and only from hosts whose addresses are
/// all public. `PublicOnlyResolver` checks again at connect time.
pub(super) fn check_media_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).map_err(|_| anyhow::anyhow!("invalid media URL"))?;
    check_media_target(&parsed)
}

pub(super) fn check_media_target(url: &reqwest::Url) -> Result<()> {
    anyhow::ensure!(url.scheme() == "https", "media URL must use https");
    let host = url
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("media URL has no host"))?;
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = literal.parse::<std::net::IpAddr>() {
        anyhow::ensure!(is_public_ip(ip), "media host is not a public address");
        return Ok(());
    }
    // A configured proxy resolves the name itself and never consults
    // PublicOnlyResolver, so check the name here too.
    public_socket_addrs(host).map(|_| ())
}

pub(super) fn public_socket_addrs(host: &str) -> Result<Vec<std::net::SocketAddr>> {
    use std::net::ToSocketAddrs;
    let addrs: Vec<_> = (host, 0).to_socket_addrs()?.collect();
    anyhow::ensure!(
        !addrs.is_empty() && addrs.iter().all(|addr| is_public_ip(addr.ip())),
        "media host does not resolve to a public address"
    );
    Ok(addrs)
}

/// Refuses host names that resolve to any non-public address, so a DNS name
/// pointing at the LAN cannot be used to reach it.
struct PublicOnlyResolver;

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || public_socket_addrs(&host))
                .await
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?
                .map_err(|error| {
                    Box::<dyn std::error::Error + Send + Sync>::from(error.to_string())
                })?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub(super) fn should_resolve_github_attachment(error: &anyhow::Error) -> bool {
    if error.chain().any(|cause| {
        cause
            .downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::status)
            .is_some_and(should_resolve_github_attachment_status)
    }) {
        return true;
    }
    error.to_string() == "media URL returned HTML (likely auth/redirect failure)"
}

pub(super) fn should_resolve_github_attachment_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 400 | 401 | 403 | 404)
}

pub(super) fn fetch_media_url(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<RemoteMedia> {
    // Only GitHub gets the token. A presigned asset URL rejects the header
    // outright ("only one auth mechanism allowed"), and an image hosted
    // anywhere else has no business seeing it.
    let token = takes_github_token(url).then(github_auth_token).flatten();
    let mut attempt = 0;
    let response = loop {
        let mut request = client.get(url);
        if let Some(token) = &token {
            request = request.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
        }
        match request.send() {
            Ok(response) => break response,
            Err(error) if attempt < 2 && super::http::retryable_read_error(&error) => {
                attempt += 1;
                tracing::warn!(attempt, "retrying_media_read");
                std::thread::sleep(Duration::from_millis(150 * attempt));
            }
            Err(error) => return Err(anyhow::anyhow!(error.without_url())),
        }
    }
    .error_for_status()
    .map_err(|error| anyhow::anyhow!(error.without_url()))?;

    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.starts_with("video/") {
        return Ok(RemoteMedia::Video);
    }
    if let Some(length) = response.content_length()
        && length > MAX_MEDIA_BYTES
    {
        anyhow::bail!("Media is too large to display ({length} bytes)");
    }

    use std::io::Read;
    let mut bytes = Vec::new();
    // The read error can carry the (possibly signed) URL, so keep only its kind.
    response
        .take(MAX_MEDIA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| anyhow::anyhow!("Failed to read media body: {}", error.kind()))?;
    if bytes.len() as u64 > MAX_MEDIA_BYTES {
        anyhow::bail!("Media is too large to display (over {MAX_MEDIA_BYTES} bytes)");
    }
    if content_type.starts_with("text/html") {
        anyhow::bail!("media URL returned HTML (likely auth/redirect failure)");
    }

    Ok(RemoteMedia::Image(bytes))
}

fn render_github_markdown(url: &str, repo_context: (&str, &str)) -> Result<String> {
    let context = format!("{}/{}", repo_context.0, repo_context.1);
    let text = format!("![image]({url})");
    let body = serde_json::json!({"text": text, "mode": "gfm", "context": context});
    let bytes = super::http::request(reqwest::Method::POST, "markdown", Some(&body))?;
    String::from_utf8(bytes).context("GitHub Markdown API returned invalid UTF-8")
}

fn is_plain_github_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if lower.contains(['?', '\\']) || lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    let decoded_dots = lower.replace("%2e", ".");
    !matches!(decoded_dots.as_str(), "" | "." | "..")
}

/// Resolve GitHub repo-relative media paths (e.g. `/{owner}/{repo}/raw/...` or
/// `../blob/...?raw=true`) against the current PR page on `github.com`.
pub(super) fn resolve_github_relative_media_url(
    url: &str,
    repo_context: Option<(&str, &str)>,
) -> Option<String> {
    let (owner, repo) = repo_context?;
    if !is_plain_github_segment(owner) || !is_plain_github_segment(repo) {
        return None;
    }
    let is_root_relative = url.starts_with('/') && !url.starts_with("//");
    let is_dot_relative = url.starts_with("../") || url.starts_with("./");
    if !is_root_relative && !is_dot_relative {
        return None;
    }
    let base = reqwest::Url::parse(&format!("https://github.com/{owner}/{repo}/pull/0")).ok()?;
    let joined = base.join(url).ok()?;
    if joined.scheme() != "https"
        || !joined
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case("github.com"))
        || joined.port().is_some()
        || !joined.username().is_empty()
        || joined.password().is_some()
    {
        return None;
    }
    Some(joined.into())
}

/// Rewrite a GitHub repository `blob`/`raw` URL or a tokenized
/// `raw.githubusercontent.com` URL into a direct `raw.githubusercontent.com`
/// URL that authenticates with the `gh` Bearer token.
pub(super) fn github_raw_file_url(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?;
    if host.eq_ignore_ascii_case("raw.githubusercontent.com") {
        let has_token = parsed
            .query_pairs()
            .any(|(name, _)| name.eq_ignore_ascii_case("token"));
        if !has_token {
            return None;
        }
        let mut stripped = parsed.clone();
        stripped.set_fragment(None);
        let kept: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(name, _)| !name.eq_ignore_ascii_case("token"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        if kept.is_empty() {
            stripped.set_query(None);
        } else {
            stripped.query_pairs_mut().clear().extend_pairs(kept);
        }
        return Some(stripped.into());
    }
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments()?.collect();
    let [owner, repo, kind, rest @ ..] = segments.as_slice() else {
        return None;
    };
    if !matches!(*kind, "blob" | "raw") || rest.len() < 2 {
        return None;
    }
    if !is_plain_github_segment(owner)
        || !is_plain_github_segment(repo)
        || rest.iter().any(|segment| segment.is_empty())
    {
        return None;
    }
    let mut raw = reqwest::Url::parse("https://raw.githubusercontent.com").ok()?;
    raw.set_path(&format!("/{owner}/{repo}/{}", rest.join("/")));
    Some(raw.into())
}

pub(super) fn github_attachment_asset_id(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    if parsed.scheme() != "https" || parsed.host_str()? != "github.com" {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments()?.collect();
    match segments.as_slice() {
        ["user-attachments", "assets", asset_id] if !asset_id.is_empty() => {
            Some((*asset_id).to_string())
        }
        [owner, repo, "assets", user_id, asset_id]
            if is_plain_github_segment(owner)
                && is_plain_github_segment(repo)
                && !user_id.is_empty()
                && user_id.bytes().all(|byte| byte.is_ascii_digit())
                && !asset_id.is_empty() =>
        {
            Some((*asset_id).to_string())
        }
        _ => None,
    }
}

pub(super) fn extract_signed_attachment_url(rendered: &str, canonical_url: &str) -> Option<String> {
    let asset_id = github_attachment_asset_id(canonical_url)?;
    let mut remaining = rendered;
    while let Some(image_start) = remaining.find("<img") {
        remaining = &remaining[image_start..];
        let tag_end = remaining.find('>')?;
        let tag = &remaining[..=tag_end];
        if let Some(src) = html_attribute(tag, "src")
            && is_signed_attachment_url(&src, &asset_id)
        {
            return Some(src);
        }
        remaining = &remaining[tag_end + 1..];
    }
    None
}

pub(super) fn html_attribute(tag: &str, target: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut index = tag.find("<img")? + 4;
    while index < bytes.len() {
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace)
            || bytes.get(index) == Some(&b'/')
        {
            index += 1;
        }
        if bytes.get(index).is_none_or(|byte| *byte == b'>') {
            return None;
        }

        let name_start = index;
        while bytes
            .get(index)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(*byte, b'=' | b'/' | b'>'))
        {
            index += 1;
        }
        if name_start == index {
            index += 1;
            continue;
        }
        let name = &tag[name_start..index];
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        if bytes.get(index) != Some(&b'=') {
            continue;
        }
        index += 1;
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        let (value_start, value_end) = match bytes.get(index).copied()? {
            quote @ (b'\'' | b'"') => {
                index += 1;
                let start = index;
                while bytes.get(index).is_some_and(|byte| *byte != quote) {
                    index += 1;
                }
                let end = index;
                index += usize::from(bytes.get(index) == Some(&quote));
                (start, end)
            }
            _ => {
                let start = index;
                while bytes
                    .get(index)
                    .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                {
                    index += 1;
                }
                (start, index)
            }
        };
        if name.eq_ignore_ascii_case(target) {
            return Some(
                tag[value_start..value_end]
                    .replace("&amp;", "&")
                    .replace("&quot;", "\"")
                    .replace("&#39;", "'")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">"),
            );
        }
    }
    None
}

pub(super) fn is_signed_attachment_url(url: &str, asset_id: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str() == Some("private-user-images.githubusercontent.com")
        && parsed.path().contains(asset_id)
        && parsed.query_pairs().any(|(name, _)| name == "jwt")
}

/// Whether a media URL is a GitHub host that authenticates with the `gh` token.
///
/// A URL that already carries its own credential is excluded: presigned hosts
/// reject a request that also sends `Authorization` ("only one auth mechanism
/// allowed"), and the signature is what grants access anyway.
pub(super) fn takes_github_token(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    let github_host = host == "github.com"
        || host.ends_with(".github.com")
        || host.ends_with(".githubusercontent.com");
    if !github_host {
        return false;
    }
    !parsed.query_pairs().any(|(name, _)| {
        let name = name.to_ascii_lowercase();
        name == "jwt" || name == "token" || name.starts_with("x-amz-")
    })
}
