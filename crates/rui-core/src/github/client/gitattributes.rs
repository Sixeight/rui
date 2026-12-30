use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::types::GitAttributesPatterns;

static LINGUIST_PATTERNS_CACHE: OnceLock<Mutex<HashMap<String, GitAttributesPatterns>>> =
    OnceLock::new();

pub(crate) fn parse_linguist_patterns(content: &str) -> GitAttributesPatterns {
    let mut patterns = GitAttributesPatterns::default();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(raw_pattern) = parts.next() else {
            continue;
        };
        let mut generated = None;
        let mut documentation = None;
        for attr in parts {
            if attr == "linguist-generated"
                || attr == "linguist-generated=true"
                || attr == "linguist-vendored"
                || attr == "linguist-vendored=true"
            {
                generated = Some(true);
            } else if attr == "linguist-generated=false"
                || attr == "-linguist-generated"
                || attr == "linguist-vendored=false"
                || attr == "-linguist-vendored"
            {
                generated = Some(false);
            } else if attr == "linguist-documentation" || attr == "linguist-documentation=true" {
                documentation = Some(true);
            } else if attr == "linguist-documentation=false" || attr == "-linguist-documentation" {
                documentation = Some(false);
            }
        }
        let pattern = raw_pattern.replace(r"\(", "(").replace(r"\)", ")");
        if let Some(value) = generated {
            patterns.generated.push((pattern.clone(), value));
        }
        if let Some(value) = documentation {
            patterns.documentation.push((pattern, value));
        }
    }
    patterns
}

#[allow(dead_code)]
pub(crate) fn parse_gitattributes_patterns(content: &str) -> Vec<(String, bool)> {
    parse_linguist_patterns(content).generated
}

#[tracing::instrument(skip_all)]
pub fn fetch_linguist_patterns(owner: &str, repo: &str) -> GitAttributesPatterns {
    let cache = LINGUIST_PATTERNS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let repo_key = format!("{owner}/{repo}");
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&repo_key)
    {
        return cached.clone();
    }
    let endpoint = format!("repos/{owner}/{repo}/contents/.gitattributes");
    let Ok(response) = super::http::request_raw(reqwest::Method::GET, &endpoint, None, &[]) else {
        return GitAttributesPatterns::default();
    };
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        let empty = GitAttributesPatterns::default();
        if let Ok(mut guard) = cache.lock() {
            guard.insert(repo_key, empty.clone());
        }
        return empty;
    }
    if !response.status().is_success() {
        return GitAttributesPatterns::default();
    }
    let Ok(output) = super::http::response_body(response) else {
        return GitAttributesPatterns::default();
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output) else {
        return GitAttributesPatterns::default();
    };
    let Some(encoded) = json["content"].as_str() else {
        return GitAttributesPatterns::default();
    };

    let clean: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    use base64::Engine;
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(&clean) else {
        return GitAttributesPatterns::default();
    };
    let Ok(content) = String::from_utf8(decoded) else {
        return GitAttributesPatterns::default();
    };

    let patterns = parse_linguist_patterns(&content);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(repo_key, patterns.clone());
    }
    patterns
}

#[allow(dead_code)]
pub fn fetch_generated_patterns(owner: &str, repo: &str) -> Vec<(String, bool)> {
    fetch_linguist_patterns(owner, repo).generated
}

fn pattern_matches(pattern: &str, path: &str) -> bool {
    crate::diff_analysis::path_pattern_matches(pattern, path)
}

pub fn is_generated_path(path: &str, patterns: &[String]) -> bool {
    path.to_ascii_lowercase().ends_with(".har") || patterns.iter().any(|p| pattern_matches(p, path))
}

/// Like `is_generated_path` but supports gitattributes-style override
/// where `linguist-generated=false` can negate a broader `=true` pattern.
/// Uses last-match-wins semantics matching gitattributes behavior.
pub fn is_generated_by_attrs(path: &str, patterns: &[(String, bool)]) -> bool {
    is_attr_enabled(path, patterns)
}

pub fn is_documentation_by_attrs(path: &str, patterns: &[(String, bool)]) -> bool {
    is_attr_enabled(path, patterns)
}

fn is_attr_enabled(path: &str, patterns: &[(String, bool)]) -> bool {
    let mut result = false;
    for (pattern, enabled) in patterns {
        if pattern_matches(pattern, path) {
            result = *enabled;
        }
    }
    result
}
