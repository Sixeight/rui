use std::collections::HashSet;

use anyhow::{Context, Result};

const MAX_PR_TITLE_BATCH_SIZE: usize = 25;

#[tracing::instrument(skip_all)]
pub fn fetch_pr_titles(owner: &str, repo: &str, numbers: &[u64]) -> Result<Vec<(u64, String)>> {
    let mut seen = HashSet::new();
    let numbers: Vec<_> = numbers
        .iter()
        .copied()
        .filter(|number| seen.insert(*number))
        .collect();
    if numbers.is_empty() {
        return Ok(Vec::new());
    }
    if numbers.len() > MAX_PR_TITLE_BATCH_SIZE {
        anyhow::bail!("Too many PR titles requested in one batch");
    }

    let query = pr_title_query(&numbers);
    let output = super::http::graphql_query_variables(
        &query,
        serde_json::json!({"owner": owner, "repo": repo}),
    )
    .context("Failed to fetch PR titles")?;

    pr_titles(&output, &numbers)
}

fn pr_title_query(numbers: &[u64]) -> String {
    let fields = numbers
        .iter()
        .enumerate()
        .map(|(index, number)| {
            format!("pr_{index}: pullRequest(number: {number}) {{ number title }}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "query($owner: String!, $repo: String!) {{ repository(owner: $owner, name: $repo) {{ {fields} }} }}"
    )
}

fn pr_titles(json: &serde_json::Value, numbers: &[u64]) -> Result<Vec<(u64, String)>> {
    if json["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        anyhow::bail!("GitHub GraphQL PR title query returned errors");
    }
    let repository = json["data"]["repository"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("Repository was not found in PR title response"))?;

    Ok(numbers
        .iter()
        .enumerate()
        .filter_map(|(index, requested_number)| {
            let pr = repository.get(&format!("pr_{index}"))?;
            let title = pr["title"].as_str()?;
            if title.trim().is_empty() {
                return None;
            }
            let number = pr["number"].as_u64().unwrap_or(*requested_number);
            Some((number, title.to_string()))
        })
        .collect())
}

#[cfg(test)]
fn parse_pr_titles(stdout: &[u8], numbers: &[u64]) -> Result<Vec<(u64, String)>> {
    pr_titles(
        &serde_json::from_slice(stdout).context("Invalid PR title response")?,
        numbers,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_title_query_uses_variables_and_one_alias_per_number() {
        let query = pr_title_query(&[42, 43]);

        assert!(query.contains("repository(owner: $owner, name: $repo)"));
        assert!(query.contains("pr_0: pullRequest(number: 42) { number title }"));
        assert!(query.contains("pr_1: pullRequest(number: 43) { number title }"));
    }

    #[test]
    fn parses_titles_for_pull_requests_and_skips_issue_numbers() {
        let response = br#"{"data":{"repository":{"pr_0":{"number":42,"title":"Input handling"},"pr_1":null}}}"#;

        assert_eq!(
            parse_pr_titles(response, &[42, 43]).unwrap(),
            vec![(42, "Input handling".to_string())]
        );
    }
}
