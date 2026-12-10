#[derive(Debug, PartialEq)]
pub enum SearchToken {
    Label(Vec<String>),
    Author(Vec<String>),
    FreeText(String),
}

#[derive(Debug)]
pub struct ParsedSearch {
    tokens: Vec<SearchToken>,
}

impl ParsedSearch {
    pub fn parse(query: &str) -> Self {
        let tokens = query
            .split_whitespace()
            .filter_map(|word| {
                if let Some(rest) = word.strip_prefix("label:") {
                    let values: Vec<String> = rest
                        .split(',')
                        .map(|s| s.to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if values.is_empty() {
                        None
                    } else {
                        Some(SearchToken::Label(values))
                    }
                } else if let Some(rest) = word.strip_prefix("author:") {
                    let values: Vec<String> = rest
                        .split(',')
                        .map(|s| s.to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if values.is_empty() {
                        None
                    } else {
                        Some(SearchToken::Author(values))
                    }
                } else {
                    Some(SearchToken::FreeText(word.to_string()))
                }
            })
            .collect();
        Self { tokens }
    }

    /// Each inner Vec is OR, groups are AND.
    pub fn label_groups(&self) -> Vec<Vec<&str>> {
        self.tokens
            .iter()
            .filter_map(|t| match t {
                SearchToken::Label(vals) => Some(vals.iter().map(|s| s.as_str()).collect()),
                _ => None,
            })
            .collect()
    }

    /// All author values flattened (OR).
    pub fn authors(&self) -> Vec<&str> {
        self.tokens
            .iter()
            .filter_map(|t| match t {
                SearchToken::Author(vals) => Some(vals.iter().map(|s| s.as_str())),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// FreeText tokens joined by space.
    pub fn free_text(&self) -> String {
        self.tokens
            .iter()
            .filter_map(|t| match t {
                SearchToken::FreeText(s) => Some(s.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[cfg(test)]
    pub fn has_structured_tokens(&self) -> bool {
        self.tokens
            .iter()
            .any(|t| !matches!(t, SearchToken::FreeText(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query() {
        let p = ParsedSearch::parse("");
        assert!(p.label_groups().is_empty());
        assert!(p.authors().is_empty());
        assert!(p.free_text().is_empty());
    }

    #[test]
    fn free_text_only() {
        let p = ParsedSearch::parse("fix bug");
        assert!(p.label_groups().is_empty());
        assert!(p.authors().is_empty());
        assert_eq!(p.free_text(), "fix bug");
    }

    #[test]
    fn single_label() {
        let p = ParsedSearch::parse("label:bug");
        assert_eq!(p.label_groups(), vec![vec!["bug"]]);
        assert!(p.free_text().is_empty());
    }

    #[test]
    fn label_or_comma() {
        let p = ParsedSearch::parse("label:bug,feat");
        assert_eq!(p.label_groups(), vec![vec!["bug", "feat"]]);
    }

    #[test]
    fn label_and_multiple_groups() {
        let p = ParsedSearch::parse("label:bug label:feat");
        assert_eq!(p.label_groups(), vec![vec!["bug"], vec!["feat"]]);
    }

    #[test]
    fn author_single() {
        let p = ParsedSearch::parse("author:alice");
        assert_eq!(p.authors(), vec!["alice"]);
    }

    #[test]
    fn author_or_comma() {
        let p = ParsedSearch::parse("author:alice,bob");
        assert_eq!(p.authors(), vec!["alice", "bob"]);
    }

    #[test]
    fn author_multiple_tokens() {
        let p = ParsedSearch::parse("author:alice author:bob");
        assert_eq!(p.authors(), vec!["alice", "bob"]);
    }

    #[test]
    fn mixed_query() {
        let p = ParsedSearch::parse("label:bug fix");
        assert_eq!(p.label_groups(), vec![vec!["bug"]]);
        assert_eq!(p.free_text(), "fix");
    }

    #[test]
    fn empty_label_ignored() {
        let p = ParsedSearch::parse("label:");
        assert!(p.label_groups().is_empty());
    }

    #[test]
    fn trailing_comma_ignored() {
        let p = ParsedSearch::parse("label:bug,");
        assert_eq!(p.label_groups(), vec![vec!["bug"]]);
    }

    #[test]
    fn unknown_prefix_is_free_text() {
        let p = ParsedSearch::parse("status:open");
        assert_eq!(p.free_text(), "status:open");
        assert!(p.label_groups().is_empty());
    }

    #[test]
    fn has_structured_tokens_false_for_free_text() {
        let p = ParsedSearch::parse("fix bug");
        assert!(!p.has_structured_tokens());
    }

    #[test]
    fn has_structured_tokens_true_for_label() {
        let p = ParsedSearch::parse("label:bug fix");
        assert!(p.has_structured_tokens());
    }
}
