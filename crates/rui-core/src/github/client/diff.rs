use std::collections::HashMap;

use anyhow::{Context, Result};

use crate::types::DiffFile;

#[tracing::instrument(skip_all)]
pub fn fetch_diff_patch(owner: &str, repo: &str, number: u64) -> Result<String> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}");
    let response = super::http::request_raw(
        reqwest::Method::GET,
        &endpoint,
        None,
        &[("Accept", "application/vnd.github.v3.diff")],
    )?;
    Ok(String::from_utf8(super::http::response_body(response)?)?)
}

#[tracing::instrument(skip_all)]
pub fn fetch_diff_files(owner: &str, repo: &str, number: u64) -> Result<Vec<DiffFile>> {
    let endpoint = format!("repos/{owner}/{repo}/pulls/{number}/files?per_page=100");
    let items = super::http::array_pages(&endpoint)?;
    Ok(parse_diff_files_values(items))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn parse_diff_files_response(body: &str) -> Result<Vec<DiffFile>> {
    let files: Vec<serde_json::Value> =
        serde_json::from_str(body).context("Failed to parse PR files response")?;
    Ok(parse_diff_files_values(files))
}

pub(super) fn parse_diff_files_values(files: Vec<serde_json::Value>) -> Vec<DiffFile> {
    let mut diff_files = Vec::with_capacity(files.len());
    for file in files {
        let path = file["filename"].as_str().unwrap_or("unknown").to_string();
        let previous_path = file["previous_filename"].as_str().map(|s| s.to_string());
        let patch = file["patch"].as_str().unwrap_or("");
        let status = file["status"].as_str().unwrap_or("");

        let mut diff_file = if patch.is_empty() {
            DiffFile::from_status(&path, status)
        } else {
            let expected_add = file["additions"].as_u64().map(|v| v as usize);
            let expected_del = file["deletions"].as_u64().map(|v| v as usize);
            DiffFile::from_patch_with_expected(&path, patch, status, expected_add, expected_del)
        };

        if status == "renamed" {
            diff_file.previous_path = previous_path;
        }

        diff_files.push(diff_file);
    }

    diff_files
}

#[tracing::instrument(skip_all)]
pub fn fetch_raw_diff(owner: &str, repo: &str, number: u64) -> Result<HashMap<String, DiffFile>> {
    let raw = fetch_diff_patch(owner, repo, number)?;
    Ok(parse_raw_diff(&raw))
}

pub(super) fn parse_raw_diff(raw: &str) -> HashMap<String, DiffFile> {
    let mut result = HashMap::new();

    // Split into per-file sections by "diff --git" boundaries
    let mut sections: Vec<&str> = Vec::new();
    let mut last = 0;
    for (i, _) in raw.match_indices("\ndiff --git ") {
        sections.push(&raw[last..i]);
        last = i + 1; // skip the leading newline
    }
    if last < raw.len() {
        sections.push(&raw[last..]);
    }

    for section in sections {
        if !section.starts_with("diff --git ") {
            continue;
        }

        // Extract path from "diff --git a/path b/path"
        let first_line = section.lines().next().unwrap_or("");
        let path = parse_diff_git_path(first_line);
        if path.is_empty() {
            continue;
        }

        // Extract the status from the diff header lines
        let status = if section.contains("\nnew file mode ") {
            "added"
        } else if section.contains("\ndeleted file mode ") {
            "removed"
        } else if section.contains("\nrename from ") {
            "renamed"
        } else {
            "modified"
        };

        // Extract the patch portion (from first @@ line onwards)
        let patch = if let Some(hunk_start) = section.find("\n@@") {
            &section[hunk_start + 1..]
        } else {
            continue;
        };

        let file = DiffFile::from_patch(&path, patch, status);
        result.insert(path, file);
    }

    result
}

pub(super) fn parse_diff_git_path(line: &str) -> String {
    // "diff --git a/path/to/file b/path/to/file"
    let rest = match line.strip_prefix("diff --git ") {
        Some(r) => r,
        None => return String::new(),
    };
    // Find " b/" separator — handle paths that may contain spaces
    if let Some(pos) = rest.find(" b/") {
        rest[pos + 3..].to_string()
    } else {
        String::new()
    }
}
