use std::collections::HashSet;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::codeowners::OwnerGroup;

const CODE_OWNERS_QUERY: &str = r#"query($owner: String!, $repo: String!, $number: Int!, $github: String!, $root: String!, $docs: String!) {
  repository(owner: $owner, name: $repo) {
    github: object(expression: $github) { ... on Blob { text } }
    root: object(expression: $root) { ... on Blob { text } }
    docs: object(expression: $docs) { ... on Blob { text } }
    pullRequest(number: $number) {
      latestReviews(first: 100) {
        nodes {
          state
          author { login }
          onBehalfOf(first: 20) { nodes { combinedSlug } }
        }
      }
    }
  }
}"#;

/// Owner groups covering the changed files, or `None` when the base branch has no CODEOWNERS.
pub fn fetch_code_owner_groups(
    owner: &str,
    repo: &str,
    number: u64,
    base_ref_name: &str,
    paths: &[String],
) -> Result<Option<Vec<OwnerGroup>>> {
    let variables = serde_json::json!({
        "owner": owner,
        "repo": repo,
        "number": number,
        "github": format!("{base_ref_name}:.github/CODEOWNERS"),
        "root": format!("{base_ref_name}:CODEOWNERS"),
        "docs": format!("{base_ref_name}:docs/CODEOWNERS"),
    });
    let json = super::http::graphql_query_variables(CODE_OWNERS_QUERY, variables)
        .context("Failed to fetch CODEOWNERS")?;
    Ok(groups_from_response(&json["data"]["repository"], paths))
}

fn groups_from_response(repository: &Value, paths: &[String]) -> Option<Vec<OwnerGroup>> {
    let text = ["github", "root", "docs"]
        .iter()
        .find_map(|key| repository[key]["text"].as_str())?;
    let rules = crate::codeowners::parse_codeowners(text);
    let approvers = approvers(&repository["pullRequest"]["latestReviews"]["nodes"]);
    Some(crate::codeowners::owner_groups(
        &rules,
        paths.iter().map(String::as_str),
        &approvers,
    ))
}

fn approvers(reviews: &Value) -> HashSet<String> {
    let mut approvers = HashSet::new();
    for review in reviews.as_array().into_iter().flatten() {
        if review["state"].as_str() != Some("APPROVED") {
            continue;
        }
        if let Some(login) = review["author"]["login"].as_str() {
            approvers.insert(login.to_ascii_lowercase());
        }
        for team in review["onBehalfOf"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(slug) = team["combinedSlug"].as_str() {
                approvers.insert(slug.to_ascii_lowercase());
            }
        }
    }
    approvers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn group(owners: &[&str], approved: bool) -> OwnerGroup {
        OwnerGroup {
            owners: owners.iter().map(|owner| owner.to_string()).collect(),
            approved,
        }
    }

    #[test]
    fn missing_codeowners_yields_none() {
        let repository = serde_json::json!({
            "github": null, "root": null, "docs": null,
            "pullRequest": { "latestReviews": { "nodes": [] } }
        });
        assert_eq!(groups_from_response(&repository, &paths(&["a.rs"])), None);
    }

    #[test]
    fn github_directory_takes_precedence_over_root() {
        let repository = serde_json::json!({
            "github": { "text": "* @org/github" },
            "root": { "text": "* @org/root" },
            "docs": null,
            "pullRequest": { "latestReviews": { "nodes": [] } }
        });
        assert_eq!(
            groups_from_response(&repository, &paths(&["a.rs"])),
            Some(vec![group(&["org/github"], false)])
        );
    }

    #[test]
    fn team_approval_on_behalf_approves_its_group() {
        let repository = serde_json::json!({
            "github": null,
            "root": { "text": "/mobile/ @Org/Mobile @org/infra\n/server/ @org/backend @Bob" },
            "docs": null,
            "pullRequest": { "latestReviews": { "nodes": [
                {
                    "state": "APPROVED",
                    "author": { "login": "alice" },
                    "onBehalfOf": { "nodes": [{ "combinedSlug": "org/mobile" }] }
                },
                {
                    "state": "COMMENTED",
                    "author": { "login": "bob" },
                    "onBehalfOf": { "nodes": [] }
                }
            ] } }
        });
        assert_eq!(
            groups_from_response(&repository, &paths(&["mobile/a.kt", "server/b.go"])),
            Some(vec![
                group(&["org/mobile", "org/infra"], true),
                group(&["org/backend", "bob"], false),
            ])
        );
    }

    #[test]
    fn individual_owner_approval_approves_its_group() {
        let repository = serde_json::json!({
            "github": null,
            "root": { "text": "/server/ @org/backend @Bob" },
            "docs": null,
            "pullRequest": { "latestReviews": { "nodes": [{
                "state": "APPROVED",
                "author": { "login": "Bob" },
                "onBehalfOf": { "nodes": [] }
            }] } }
        });
        assert_eq!(
            groups_from_response(&repository, &paths(&["server/b.go"])),
            Some(vec![group(&["org/backend", "bob"], true)])
        );
    }
}
