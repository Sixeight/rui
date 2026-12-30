use super::*;

/// Cap the commit-type column so an unusually long prefix before `: ` cannot
/// crowd out the title. Standard conventional types (`refactor!`) are <= 9 cols.
pub(crate) const COMMIT_TYPE_COLUMN_MAX: usize = 12;
/// Scope tint: readable but quieter than the title, and clear of the cyan the
/// repo column uses.
pub(crate) fn scope_color() -> Color {
    crate::ui::theme::scope()
}

/// `feat(catalog-api)!: subject` split into the parts the row renders as
/// separate columns. The prefix repeats on nearly every title, so keeping it
/// out of the title column buys back a lot of room.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ConventionalTitle<'a> {
    pub(super) kind: &'a str,
    pub(super) breaking: bool,
    pub(crate) scope: Option<&'a str>,
    pub(super) subject: &'a str,
}

pub(crate) fn parse_conventional_title(title: &str) -> Option<ConventionalTitle<'_>> {
    let (head, subject) = title.split_once(": ")?;
    let (head, breaking) = match head.strip_suffix('!') {
        Some(head) => (head, true),
        None => (head, false),
    };
    let (kind, scope) = match head.split_once('(') {
        Some((kind, rest)) => (kind, Some(rest.strip_suffix(')')?)),
        None => (head, None),
    };
    if kind.is_empty() || !kind.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    if scope.is_some_and(|scope| scope.is_empty() || scope.contains(['(', ')'])) {
        return None;
    }
    if subject.is_empty() {
        return None;
    }
    Some(ConventionalTitle {
        kind,
        breaking,
        scope,
        subject,
    })
}

/// Every conventional type the list knows how to colour, in legend order.
pub const COMMIT_TYPES: [&str; 11] = [
    "feat", "fix", "refactor", "perf", "test", "docs", "ci", "build", "style", "chore", "revert",
];

/// Colour per conventional commit type.
pub fn commit_type_color(kind: &str) -> Color {
    if kind.eq_ignore_ascii_case("feat") {
        crate::ui::theme::green()
    } else if kind.eq_ignore_ascii_case("fix")
        || kind.eq_ignore_ascii_case("hotfix")
        || kind.eq_ignore_ascii_case("revert")
    {
        crate::ui::theme::red()
    } else if kind.eq_ignore_ascii_case("refactor") {
        crate::ui::theme::blue()
    } else if kind.eq_ignore_ascii_case("perf") {
        crate::ui::theme::cyan()
    } else if kind.eq_ignore_ascii_case("test") {
        crate::ui::theme::yellow()
    } else if kind.eq_ignore_ascii_case("docs") {
        crate::ui::theme::gray()
    } else if kind.eq_ignore_ascii_case("ci") || kind.eq_ignore_ascii_case("build") {
        crate::ui::theme::magenta()
    } else {
        crate::ui::theme::dark_gray()
    }
}

pub(crate) fn commit_type_text(parsed: &ConventionalTitle<'_>) -> String {
    if parsed.breaking {
        format!("{}!", parsed.kind)
    } else {
        parsed.kind.to_string()
    }
}

pub(crate) fn commit_type_style(parsed: &ConventionalTitle<'_>) -> Style {
    if parsed.breaking {
        return Style::default()
            .fg(crate::ui::theme::red())
            .add_modifier(Modifier::BOLD);
    }
    Style::default().fg(commit_type_color(parsed.kind))
}

/// The part of the title left once the conventional prefix moves to its own
/// columns. Non-conventional titles keep their whole text.
pub(crate) fn title_subject(title: &str) -> &str {
    parse_conventional_title(title).map_or(title, |parsed| parsed.subject)
}

pub(super) fn spans_width(spans: &[Span<'_>]) -> usize {
    use unicode_width::UnicodeWidthStr;

    spans.iter().map(|span| span.content.width()).sum()
}
