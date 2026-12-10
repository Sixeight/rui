use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct PrReference {
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) number: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PrTitleFetchBatch {
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) numbers: Vec<u64>,
}

const MAX_PR_TITLE_BATCH_SIZE: usize = 25;

pub(crate) fn extract_pr_references(markdown: &str, repo_base_url: &str) -> Vec<PrReference> {
    let repository = repository_from_base_url(repo_base_url);
    let mut references = Vec::new();
    let mut seen = HashSet::new();
    let mut in_code_block = false;
    let mut in_link = false;

    for event in Parser::new_ext(markdown, super::md_options()) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            Event::Start(Tag::Link { .. }) => in_link = true,
            Event::End(TagEnd::Link) => in_link = false,
            Event::Text(text) if !in_code_block && !in_link => {
                let text = text.as_ref();
                for reference in references_in_text(text, repository.as_ref()) {
                    if seen.insert(reference.clone()) {
                        references.push(reference);
                    }
                }
            }
            _ => {}
        }
    }

    references
}

pub(crate) fn replace_pr_link_titles(
    markdown: &str,
    repo_base_url: &str,
    titles: &HashMap<PrReference, String>,
) -> String {
    let repository = repository_from_base_url(repo_base_url);
    let mut replacements = Vec::new();
    let mut in_link = false;
    let mut in_code_block = false;

    for (event, range) in Parser::new_ext(markdown, super::md_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            Event::Start(Tag::Link { .. }) => in_link = true,
            Event::End(TagEnd::Link) => in_link = false,
            Event::Text(_) if !in_code_block && !in_link => {
                let source = &markdown[range.clone()];
                if let Some(repository) = repository.as_ref() {
                    for (local_range, reference) in issue_reference_ranges(source, repository) {
                        if let Some(title) = titles.get(&reference) {
                            let url =
                                canonical_pr_url(&reference).expect("valid GitHub PR reference");
                            replacements.push((
                                range.start + local_range.start..range.start + local_range.end,
                                markdown_link(reference.number, title, &url),
                            ));
                        }
                    }
                }
                for (local_range, reference) in raw_pr_url_ranges(source) {
                    if let Some(title) = titles.get(&reference) {
                        let url = canonical_pr_url(&reference).expect("valid GitHub PR reference");
                        replacements.push((
                            range.start + local_range.start..range.start + local_range.end,
                            markdown_link(reference.number, title, &url),
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    if replacements.is_empty() {
        return markdown.to_string();
    }
    replacements.sort_by_key(|(range, _)| range.start);
    let mut result = markdown.to_string();
    for (range, replacement) in replacements.into_iter().rev() {
        result.replace_range(range, &replacement);
    }
    result
}

pub(crate) fn group_pr_references(references: Vec<PrReference>) -> Vec<PrTitleFetchBatch> {
    let mut grouped: std::collections::BTreeMap<(String, String), Vec<u64>> =
        std::collections::BTreeMap::new();
    for reference in references {
        let numbers = grouped
            .entry((reference.owner, reference.repo))
            .or_default();
        if !numbers.contains(&reference.number) {
            numbers.push(reference.number);
        }
    }

    grouped
        .into_iter()
        .flat_map(|((owner, repo), numbers)| {
            numbers
                .chunks(MAX_PR_TITLE_BATCH_SIZE)
                .map(|chunk| PrTitleFetchBatch {
                    owner: owner.clone(),
                    repo: repo.clone(),
                    numbers: chunk.to_vec(),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn repository_from_base_url(url: &str) -> Option<(String, String)> {
    let path = url.strip_prefix("https://github.com/")?;
    let mut segments = path.trim_end_matches('/').split('/');
    let owner = segments.next()?;
    let repo = segments.next()?;
    if segments.next().is_some() || !valid_repo_segment(owner) || !valid_repo_segment(repo) {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

fn reference_from_url(url: &str) -> Option<PrReference> {
    let path = url.strip_prefix("https://github.com/")?;
    let mut segments = path.split('/');
    let owner = segments.next()?;
    let repo = segments.next()?;
    let kind = segments.next()?;
    let number = segments.next()?.split(['?', '#']).next()?;
    if !matches!(kind, "pull" | "issues")
        || !valid_repo_segment(owner)
        || !valid_repo_segment(repo)
        || number.is_empty()
        || !number.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some(PrReference {
        owner: owner.to_string(),
        repo: repo.to_string(),
        number: number.parse().ok()?,
    })
}

fn valid_repo_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn references_in_text(text: &str, repository: Option<&(String, String)>) -> Vec<PrReference> {
    let mut references = Vec::new();
    for (_, reference) in raw_pr_url_ranges(text) {
        references.push(reference);
    }
    if let Some(repository) = repository {
        for (_, reference) in issue_reference_ranges(text, repository) {
            references.push(reference);
        }
    }
    references
}

fn raw_pr_url_ranges(text: &str) -> Vec<(Range<usize>, PrReference)> {
    let mut ranges = Vec::new();
    let mut rest = text;
    let mut offset = 0;
    while let Some(start) = rest.find("https://github.com/") {
        let url_start = start;
        let end = rest[start..]
            .find(|character: char| character.is_whitespace() || "<>".contains(character))
            .map_or(rest.len(), |end| start + end);
        let raw =
            rest[url_start..end].trim_end_matches(['.', ',', ';', '!', '?', ')', ']', '"', '\'']);
        if let Some(reference) = reference_from_url(raw) {
            ranges.push((
                offset + url_start..offset + url_start + raw.len(),
                reference,
            ));
        }
        let advance = end.max(start + "https://github.com/".len());
        offset += advance;
        rest = &rest[advance..];
    }
    ranges
}

fn issue_reference_ranges(
    text: &str,
    repository: &(String, String),
) -> Vec<(Range<usize>, PrReference)> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] != b'#' || !bytes[index + 1].is_ascii_digit() {
            index += 1;
            continue;
        }
        if is_inside_url(text, index) {
            index += 1;
            continue;
        }
        if index > 0
            && (bytes[index - 1].is_ascii_alphanumeric() || matches!(bytes[index - 1], b'_' | b'/'))
        {
            index += 1;
            continue;
        }
        let start = index;
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
            continue;
        }
        let number = text[start + 1..index].parse().ok();
        if let Some(number) = number {
            ranges.push((
                start..index,
                PrReference {
                    owner: repository.0.clone(),
                    repo: repository.1.clone(),
                    number,
                },
            ));
        }
    }
    ranges
}

fn is_inside_url(text: &str, index: usize) -> bool {
    let token_start = text[..index]
        .rfind(|character: char| character.is_whitespace() || "()<>".contains(character))
        .map_or(0, |start| start + 1);
    text[token_start..index].contains("://")
}

fn canonical_pr_url(reference: &PrReference) -> Option<String> {
    if !valid_repo_segment(&reference.owner) || !valid_repo_segment(&reference.repo) {
        return None;
    }
    Some(format!(
        "https://github.com/{}/{}/pull/{}",
        reference.owner, reference.repo, reference.number
    ))
}

fn markdown_link(number: u64, title: &str, url: &str) -> String {
    let title = title
        .replace('\\', "\\\\")
        .replace('&', "&amp;")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("[#{number} {title}]({url})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_bare_issue_references_while_preserving_markdown_links_and_code() {
        let reference = PrReference {
            owner: "acme".to_string(),
            repo: "rocket".to_string(),
            number: 42,
        };
        let titles = HashMap::from([(reference, "Improve input handling".to_string())]);

        let rendered = replace_pr_link_titles(
            "Cherry-picked: #42 and [#42](https://github.com/acme/rocket/pull/42)\n\n`#42`\n",
            "https://github.com/acme/rocket",
            &titles,
        );

        assert_eq!(
            rendered,
            "Cherry-picked: [#42 Improve input handling](https://github.com/acme/rocket/pull/42) and [#42](https://github.com/acme/rocket/pull/42)\n\n`#42`\n"
        );
    }

    #[test]
    fn preserves_markdown_links_targeting_pr_urls() {
        let reference = PrReference {
            owner: "acme".to_string(),
            repo: "rocket".to_string(),
            number: 42,
        };
        let titles = HashMap::from([(reference, "Improve input handling".to_string())]);

        let input = concat!(
            "Inline: [Custom label](https://github.com/acme/rocket/pull/42)\n",
            "Subpath: [Diff](https://github.com/acme/rocket/pull/42/files)\n",
            "Url label: [https://github.com/acme/rocket/pull/42](https://github.com/acme/rocket/pull/42)\n",
            "Reference: [Ref PR][pr42]\n",
            "Autolink: <https://github.com/acme/rocket/pull/42>\n",
            "Bare URL: https://github.com/acme/rocket/pull/42\n",
            "\n",
            "[pr42]: https://github.com/acme/rocket/pull/42\n",
        );

        let expected = concat!(
            "Inline: [Custom label](https://github.com/acme/rocket/pull/42)\n",
            "Subpath: [Diff](https://github.com/acme/rocket/pull/42/files)\n",
            "Url label: [https://github.com/acme/rocket/pull/42](https://github.com/acme/rocket/pull/42)\n",
            "Reference: [Ref PR][pr42]\n",
            "Autolink: <https://github.com/acme/rocket/pull/42>\n",
            "Bare URL: [#42 Improve input handling](https://github.com/acme/rocket/pull/42)\n",
            "\n",
            "[pr42]: https://github.com/acme/rocket/pull/42\n",
        );

        assert_eq!(
            replace_pr_link_titles(input, "https://github.com/acme/rocket", &titles),
            expected
        );
    }

    #[test]
    fn extracts_only_bare_github_pr_references_outside_links_and_code() {
        let references = extract_pr_references(
            "#42 [PR](https://github.com/acme/rocket/pull/43/files) [#47](https://github.com/acme/rocket/pull/47) <https://github.com/acme/rocket/pull/48> [Ref][pr49] `#44`\n```\n#45\n```\nhttps://github.com/acme/rocket/pull/46.\n\n[pr49]: https://github.com/acme/rocket/pull/49\n",
            "https://github.com/acme/rocket",
        );
        assert_eq!(
            references,
            vec![
                PrReference {
                    owner: "acme".into(),
                    repo: "rocket".into(),
                    number: 42,
                },
                PrReference {
                    owner: "acme".into(),
                    repo: "rocket".into(),
                    number: 46,
                },
            ]
        );
    }

    #[test]
    fn replaces_raw_pr_urls_even_without_repo_base_url() {
        let reference = PrReference {
            owner: "acme".into(),
            repo: "rocket".into(),
            number: 42,
        };
        let titles = HashMap::from([(reference, "Input handling".to_string())]);

        assert_eq!(
            replace_pr_link_titles("See https://github.com/acme/rocket/pull/42.", "", &titles),
            "See [#42 Input handling](https://github.com/acme/rocket/pull/42)."
        );
    }

    #[test]
    fn replaces_raw_pr_urls_with_linked_titles() {
        let reference = PrReference {
            owner: "acme".into(),
            repo: "rocket".into(),
            number: 42,
        };
        let titles = HashMap::from([(reference, "Input handling".to_string())]);

        assert_eq!(
            replace_pr_link_titles(
                "See https://github.com/acme/rocket/pull/42.",
                "https://github.com/acme/rocket",
                &titles,
            ),
            "See [#42 Input handling](https://github.com/acme/rocket/pull/42)."
        );
    }

    #[test]
    fn does_not_treat_a_pr_url_fragment_as_an_issue_reference() {
        let titles = HashMap::from([
            (
                PrReference {
                    owner: "acme".into(),
                    repo: "rocket".into(),
                    number: 42,
                },
                "First PR".to_string(),
            ),
            (
                PrReference {
                    owner: "acme".into(),
                    repo: "rocket".into(),
                    number: 43,
                },
                "Second PR".to_string(),
            ),
        ]);

        assert_eq!(
            replace_pr_link_titles(
                "https://github.com/acme/rocket/pull/42?ref=#43",
                "https://github.com/acme/rocket",
                &titles,
            ),
            "[#42 First PR](https://github.com/acme/rocket/pull/42)"
        );
    }

    #[test]
    fn groups_pr_title_requests_by_repository_and_limits_batch_size() {
        let references = (1..=26)
            .map(|number| PrReference {
                owner: "acme".to_string(),
                repo: "rocket".to_string(),
                number,
            })
            .chain([PrReference {
                owner: "octo".to_string(),
                repo: "demo".to_string(),
                number: 7,
            }])
            .collect();

        let batches = group_pr_references(references);

        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0].numbers.len(), 25);
        assert_eq!(batches[1].numbers, vec![26]);
        assert_eq!(batches[2].owner, "octo");
    }
}
