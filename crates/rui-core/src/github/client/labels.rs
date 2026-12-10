use anyhow::{Context, Result};
use serde_json::Value;

use crate::types::PrLabel;

fn repo_labels_endpoint(owner: &str, repo: &str) -> String {
    format!("repos/{owner}/{repo}/labels?per_page=100")
}

fn issue_labels_endpoint(owner: &str, repo: &str, number: u64) -> String {
    format!("repos/{owner}/{repo}/issues/{number}/labels")
}

fn set_labels_body(labels: &[String]) -> Value {
    serde_json::json!({ "labels": labels })
}

fn parse_label_values(items: &[Value]) -> Vec<PrLabel> {
    items
        .iter()
        .filter_map(|item| {
            let name = item["name"].as_str()?.to_string();
            let color = super::parse_hex_color(item["color"].as_str().unwrap_or(""));
            Some(PrLabel { name, color })
        })
        .collect()
}

#[tracing::instrument(skip_all)]
pub fn fetch_repo_labels(owner: &str, repo: &str) -> Result<Vec<PrLabel>> {
    let endpoint = repo_labels_endpoint(owner, repo);
    let items = super::http::array_pages(&endpoint).context("Failed to fetch repository labels")?;
    Ok(parse_label_values(&items))
}

#[tracing::instrument(skip_all)]
pub fn set_pr_labels(
    owner: &str,
    repo: &str,
    number: u64,
    labels: &[String],
) -> Result<Vec<PrLabel>> {
    let endpoint = issue_labels_endpoint(owner, repo, number);
    let body = set_labels_body(labels);
    let response = super::http::request(reqwest::Method::PUT, &endpoint, Some(&body))
        .context("Failed to update PR labels")?;
    let items: Vec<Value> =
        super::http::parse_json(&response).context("Failed to parse updated PR labels")?;
    Ok(parse_label_values(&items))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_endpoints_use_rest_issues_and_repo_labels_paths() {
        assert_eq!(
            repo_labels_endpoint("octo", "repo"),
            "repos/octo/repo/labels?per_page=100"
        );
        assert_eq!(
            issue_labels_endpoint("octo", "repo", 42),
            "repos/octo/repo/issues/42/labels"
        );
    }

    #[test]
    fn set_labels_body_wraps_label_names_including_empty_clear() {
        assert_eq!(
            set_labels_body(&["bug".into(), "good first issue".into()]),
            serde_json::json!({ "labels": ["bug", "good first issue"] })
        );
        assert_eq!(set_labels_body(&[]), serde_json::json!({ "labels": [] }));
    }

    #[test]
    fn parse_label_values_extracts_names_and_rgb_colors() {
        let items: Vec<Value> = serde_json::from_str(
            r#"[
                {"name": "bug", "color": "d73a4a"},
                {"name": "docs", "color": "invalid"},
                {"color": "ffffff"}
            ]"#,
        )
        .unwrap();

        assert_eq!(
            parse_label_values(&items),
            vec![
                PrLabel {
                    name: "bug".into(),
                    color: Some((0xd7, 0x3a, 0x4a)),
                },
                PrLabel {
                    name: "docs".into(),
                    color: None,
                },
            ]
        );
    }
}
