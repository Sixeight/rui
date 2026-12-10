use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub struct CodeOwnersRule {
    pub pattern: String,
    pub owners: Vec<String>,
}

pub fn parse_codeowners(text: &str) -> Vec<CodeOwnersRule> {
    text.lines()
        .filter_map(|line| {
            let line = line.split(" #").next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let mut tokens = line.split_whitespace();
            let pattern = tokens.next()?.to_string();
            let owners = tokens
                .map(|owner| owner.trim_start_matches('@').to_ascii_lowercase())
                .collect();
            Some(CodeOwnersRule { pattern, owners })
        })
        .collect()
}

pub fn codeowners_pattern_matches(pattern: &str, path: &str) -> bool {
    let directory_only = pattern.ends_with('/');
    let trimmed = pattern.trim_start_matches('/').trim_end_matches('/');
    let anchored = pattern.starts_with('/') || trimmed.contains('/');
    let base = if anchored {
        trimmed.to_string()
    } else {
        format!("**/{trimmed}")
    };
    if !directory_only && glob_match::glob_match(&base, path) {
        return true;
    }
    !trimmed.ends_with("/*") && glob_match::glob_match(&format!("{base}/**"), path)
}

pub fn owners_for_path<'a>(rules: &'a [CodeOwnersRule], path: &str) -> &'a [String] {
    rules
        .iter()
        .rev()
        .find(|rule| codeowners_pattern_matches(&rule.pattern, path))
        .map_or(&[], |rule| rule.owners.as_slice())
}

/// Owners any one of whom can approve for the files they cover.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnerGroup {
    pub owners: Vec<String>,
    pub approved: bool,
}

/// Every group must be approved before the PR can merge.
pub fn owner_groups<'a>(
    rules: &[CodeOwnersRule],
    paths: impl IntoIterator<Item = &'a str>,
    approvers: &HashSet<String>,
) -> Vec<OwnerGroup> {
    let mut groups: Vec<OwnerGroup> = Vec::new();
    for path in paths {
        let owners = owners_for_path(rules, path);
        if owners.is_empty() || groups.iter().any(|group| group.owners == owners) {
            continue;
        }
        groups.push(OwnerGroup {
            owners: owners.to_vec(),
            approved: owners.iter().any(|owner| approvers.contains(owner)),
        });
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(text: &str) -> Vec<CodeOwnersRule> {
        parse_codeowners(text)
    }

    fn approvers(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn parse_codeowners_skips_comments_and_strips_at_signs() {
        let parsed = rules("# header\n\n*.rs @Org/Backend @alice # trailing\n/docs/\n");
        assert_eq!(
            parsed,
            vec![
                CodeOwnersRule {
                    pattern: "*.rs".to_string(),
                    owners: vec!["org/backend".to_string(), "alice".to_string()],
                },
                CodeOwnersRule {
                    pattern: "/docs/".to_string(),
                    owners: vec![],
                },
            ]
        );
    }

    #[test]
    fn pattern_without_slash_matches_at_any_depth() {
        assert!(codeowners_pattern_matches("*.js", "a/b/c.js"));
        assert!(codeowners_pattern_matches("*", "a/b/c.js"));
        assert!(!codeowners_pattern_matches("*.js", "a/b/c.ts"));
    }

    #[test]
    fn directory_pattern_matches_everything_below_it() {
        assert!(codeowners_pattern_matches("apps/", "x/apps/y/z.rs"));
        assert!(codeowners_pattern_matches(
            "/build/logs/",
            "build/logs/a/b.log"
        ));
        assert!(!codeowners_pattern_matches(
            "/build/logs/",
            "x/build/logs/b.log"
        ));
        assert!(codeowners_pattern_matches(
            "/apps/github",
            "apps/github/x.rs"
        ));
    }

    #[test]
    fn trailing_star_matches_only_direct_children() {
        assert!(codeowners_pattern_matches("docs/*", "docs/a.md"));
        assert!(!codeowners_pattern_matches("docs/*", "docs/sub/a.md"));
    }

    #[test]
    fn last_matching_rule_wins_even_with_no_owners() {
        let parsed = rules("* @org/all\n/android/ @org/android\n/android/generated/\n");
        assert_eq!(owners_for_path(&parsed, "README.md"), ["org/all"]);
        assert_eq!(owners_for_path(&parsed, "android/a.kt"), ["org/android"]);
        assert!(owners_for_path(&parsed, "android/generated/b.kt").is_empty());
    }

    fn group(owners: &[&str], approved: bool) -> OwnerGroup {
        OwnerGroup {
            owners: owners.iter().map(|owner| owner.to_string()).collect(),
            approved,
        }
    }

    #[test]
    fn owners_on_one_line_form_a_single_or_group() {
        let parsed = rules("/mobile/ @org/mobile @org/infra\n/server/ @org/backend\n");
        let groups = owner_groups(
            &parsed,
            ["mobile/a.kt", "mobile/b.kt", "server/c.go"],
            &approvers(&[]),
        );
        assert_eq!(
            groups,
            vec![
                group(&["org/mobile", "org/infra"], false),
                group(&["org/backend"], false),
            ]
        );
    }

    #[test]
    fn group_is_approved_by_any_one_of_its_owners() {
        let parsed = rules("/mobile/ @org/mobile @org/infra\n/server/ @org/backend\n");
        let groups = owner_groups(
            &parsed,
            ["mobile/a.kt", "server/c.go"],
            &approvers(&["org/infra"]),
        );
        assert_eq!(
            groups,
            vec![
                group(&["org/mobile", "org/infra"], true),
                group(&["org/backend"], false),
            ]
        );
    }

    #[test]
    fn unowned_files_add_no_group() {
        let parsed = rules("/mobile/ @org/mobile\n");
        let groups = owner_groups(&parsed, ["server/c.go"], &approvers(&[]));
        assert!(groups.is_empty());
    }
}
