use rui_core::types::*;

pub trait PrStatePresentation {
    fn color(self) -> ratatui::style::Color;
}
impl PrStatePresentation for PrState {
    fn color(self) -> ratatui::style::Color {
        match self {
            Self::Open => crate::ui::theme::green(),
            Self::Closed => crate::ui::theme::red(),
            Self::Merged => crate::ui::theme::magenta(),
        }
    }
}

pub trait ReviewerStatePresentation {
    fn color(&self) -> ratatui::style::Color;
}
impl ReviewerStatePresentation for ReviewerState {
    fn color(&self) -> ratatui::style::Color {
        match self {
            ReviewerState::Approved => crate::ui::theme::green(),
            ReviewerState::ChangesRequested => crate::ui::theme::red(),
            ReviewerState::Commented => crate::ui::theme::yellow(),
            ReviewerState::Dismissed => crate::ui::theme::dark_gray(),
            ReviewerState::Pending => crate::ui::theme::yellow(),
        }
    }
}

pub trait CheckRunPresentation {
    fn status_icon(&self) -> (&'static str, ratatui::style::Color);
    fn status_icon_for_mode(
        &self,
        mode: crate::ui::icons::IconMode,
    ) -> (&'static str, ratatui::style::Color);
}
impl CheckRunPresentation for CheckRun {
    fn status_icon(&self) -> (&'static str, ratatui::style::Color) {
        self.status_icon_for_mode(crate::ui::icons::mode())
    }

    fn status_icon_for_mode(
        &self,
        mode: crate::ui::icons::IconMode,
    ) -> (&'static str, ratatui::style::Color) {
        use crate::ui::icons::{CiIconKind, ci_symbol_for_mode};
        let (kind, color) = match self.state {
            ChecksState::Success => (CiIconKind::Success, crate::ui::theme::green()),
            ChecksState::Failure => (CiIconKind::Failure, crate::ui::theme::red()),
            ChecksState::Pending if self.is_running() => {
                (CiIconKind::Running, crate::ui::theme::yellow())
            }
            ChecksState::Pending => (CiIconKind::Pending, crate::ui::theme::blue()),
            ChecksState::Unknown => (CiIconKind::Unknown, crate::ui::theme::dark_gray()),
        };
        (ci_symbol_for_mode(mode, kind), color)
    }
}

pub trait PullRequestPresentation {
    fn checks_icon(&self) -> (String, ratatui::style::Color);
    fn checks_icon_for_mode(
        &self,
        mode: crate::ui::icons::IconMode,
    ) -> (String, ratatui::style::Color);
}
impl PullRequestPresentation for PullRequest {
    fn checks_icon(&self) -> (String, ratatui::style::Color) {
        self.checks_icon_for_mode(crate::ui::icons::mode())
    }

    fn checks_icon_for_mode(
        &self,
        mode: crate::ui::icons::IconMode,
    ) -> (String, ratatui::style::Color) {
        use crate::ui::icons::{CiIconKind, ci_symbol_for_mode};
        use unicode_width::UnicodeWidthStr;
        let (kind, color) = match self.checks_state {
            ChecksState::Success => (CiIconKind::Success, crate::ui::theme::green()),
            ChecksState::Failure => (CiIconKind::Failure, crate::ui::theme::red()),
            ChecksState::Pending if self.has_only_pending_checks() => {
                (CiIconKind::Pending, crate::ui::theme::blue())
            }
            ChecksState::Pending => (CiIconKind::Running, crate::ui::theme::yellow()),
            ChecksState::Unknown => (CiIconKind::Unknown, crate::ui::theme::dark_gray()),
        };
        let icon = ci_symbol_for_mode(mode, kind);
        let pad = 2usize.saturating_sub(UnicodeWidthStr::width(icon));
        (format!("{icon}{}", " ".repeat(pad)), color)
    }
}

pub trait CommentThreadPresentation {
    fn display_lines(&self) -> usize;
}
impl CommentThreadPresentation for CommentThread {
    fn display_lines(&self) -> usize {
        let mut count = 0;
        for comment in &self.comments {
            count += 1; // header line
            count += comment.body.lines().count().max(1); // body lines
            if !comment.reactions.is_empty() {
                count += 2; // spacer + reaction line
            }
            count += 1; // separator
        }
        count.saturating_sub(1) // remove trailing separator
    }
}

pub trait PendingReviewCommentPresentation {
    fn display_lines(&self) -> usize;
}
impl PendingReviewCommentPresentation for PendingReviewComment {
    fn display_lines(&self) -> usize {
        3 + self.body.lines().count().max(1)
    }
}

pub enum Screen {
    List,
    Review(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PrPanelView {
    None,
    Conversation,
    Activity,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DiffViewMode {
    Unified,
    SideBySide,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DiffFocus {
    FileList,
    DiffContent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileListViewMode {
    Flat,
    #[default]
    Categories,
}

/// Category and language entries are display-only. Directories in category
/// view repeat, so navigation also skips those entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileListLayoutItem {
    Category(ReviewFileCategory),
    Language(&'static str),
    Directory {
        path: String,
        collapsed: bool,
        category: Option<ReviewFileCategory>,
    },
    File(usize),
}

impl FileListViewMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Flat => Self::Categories,
            Self::Categories => Self::Flat,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Categories => "categories",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SortKey {
    Attention,
    Updated,
    Author,
    Created,
}

impl SortKey {
    pub fn next(self) -> Self {
        match self {
            SortKey::Attention => SortKey::Updated,
            SortKey::Updated => SortKey::Author,
            SortKey::Author => SortKey::Created,
            SortKey::Created => SortKey::Attention,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Attention => "attention",
            SortKey::Updated => "updated",
            SortKey::Author => "author",
            SortKey::Created => "created",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn toggle(self) -> Self {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            SortDir::Asc => "↑",
            SortDir::Desc => "↓",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommentSortKey {
    #[default]
    Created,
    Updated,
    Path,
    Unresolved,
}

impl CommentSortKey {
    pub fn next(self) -> Self {
        match self {
            Self::Created => Self::Updated,
            Self::Updated => Self::Path,
            Self::Path => Self::Unresolved,
            Self::Unresolved => Self::Created,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Path => "path",
            Self::Unresolved => "unresolved",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FileSortKey {
    /// Dependency-first clusters, prioritizing shared dependencies.
    Deps,
    Path,
    Changes,
    Category,
}

impl FileSortKey {
    pub fn next(self) -> Self {
        match self {
            FileSortKey::Deps => FileSortKey::Path,
            FileSortKey::Path => FileSortKey::Changes,
            FileSortKey::Changes => FileSortKey::Category,
            FileSortKey::Category => FileSortKey::Deps,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FileSortKey::Deps => "deps",
            FileSortKey::Path => "path",
            FileSortKey::Changes => "changes",
            FileSortKey::Category => "category",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SubmitFocus {
    Body,
    EventComment,
    EventApprove,
    EventRequestChanges,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MergeFocus {
    Body,
    ScopeSingle,
    ScopeStack,
    MethodSquash,
    MethodMerge,
    MethodRebase,
}

#[cfg(test)]
mod file_sort_key_tests {
    use super::{FileListViewMode, FileSortKey, SortKey};

    #[test]
    fn pr_sort_cycle_uses_attention_updated_author_and_created() {
        assert_eq!(SortKey::Attention.next(), SortKey::Updated);
        assert_eq!(SortKey::Updated.next(), SortKey::Author);
        assert_eq!(SortKey::Author.next(), SortKey::Created);
        assert_eq!(SortKey::Created.next(), SortKey::Attention);
    }

    #[test]
    fn cycle_and_labels_match_sort_modes() {
        assert_eq!(FileSortKey::Deps.next(), FileSortKey::Path);
        assert_eq!(FileSortKey::Path.next(), FileSortKey::Changes);
        assert_eq!(FileSortKey::Changes.next(), FileSortKey::Category);
        assert_eq!(FileSortKey::Category.next(), FileSortKey::Deps);

        assert_eq!(FileSortKey::Deps.label(), "deps");
        assert_eq!(FileSortKey::Path.label(), "path");
        assert_eq!(FileSortKey::Changes.label(), "changes");
        assert_eq!(FileSortKey::Category.label(), "category");
    }

    #[test]
    fn comment_sort_cycle_and_labels_cover_all_modes() {
        use super::CommentSortKey;

        assert_eq!(CommentSortKey::default(), CommentSortKey::Created);
        assert_eq!(CommentSortKey::Created.next(), CommentSortKey::Updated);
        assert_eq!(CommentSortKey::Updated.next(), CommentSortKey::Path);
        assert_eq!(CommentSortKey::Path.next(), CommentSortKey::Unresolved);
        assert_eq!(CommentSortKey::Unresolved.next(), CommentSortKey::Created);

        assert_eq!(CommentSortKey::Created.label(), "created");
        assert_eq!(CommentSortKey::Updated.label(), "updated");
        assert_eq!(CommentSortKey::Path.label(), "path");
        assert_eq!(CommentSortKey::Unresolved.label(), "unresolved");
    }

    #[test]
    fn file_list_view_mode_toggles_between_flat_and_categories() {
        assert_eq!(FileListViewMode::default(), FileListViewMode::Categories);
        assert_eq!(
            FileListViewMode::Categories.toggle(),
            FileListViewMode::Flat
        );
        assert_eq!(
            FileListViewMode::Flat.toggle(),
            FileListViewMode::Categories
        );
        assert_eq!(FileListViewMode::Flat.label(), "flat");
        assert_eq!(FileListViewMode::Categories.label(), "categories");
    }
}

#[cfg(test)]
mod comment_tests {
    use super::*;
    use std::collections::HashMap;
    #[test]
    fn comment_thread_display_lines_counts_reaction_spacer() {
        let mut reactions = HashMap::new();
        reactions.insert("+1".to_string(), 1);

        let thread = CommentThread {
            node_id: "thread".to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(1),
            original_line: None,
            side: "RIGHT".to_string(),
            comments: vec![ReviewComment {
                is_minimized: false,
                id: 1,
                node_id: "comment".to_string(),
                html_url: String::new(),
                review_id: None,
                author: "alice".to_string(),
                body: "body".to_string(),
                created_at: "2026-03-09T00:00:00Z".to_string(),
                updated_at: String::new(),
                path: "src/lib.rs".to_string(),
                line: Some(1),
                original_line: None,
                side: "RIGHT".to_string(),
                reactions,
            }],
            is_resolved: false,
            is_outdated: false,
        };

        assert_eq!(thread.display_lines(), 4);
    }

    #[test]
    fn checks_icon_distinguishes_running_from_pending_only_checks() {
        let mut pr = PullRequest::for_test("o", "r", 1);
        pr.checks_state = ChecksState::Pending;

        // Pending without hydrated runs keeps the active running icon.
        assert_eq!(
            pr.checks_icon(),
            ("○ ".to_string(), crate::ui::theme::yellow())
        );

        let pending_only_run = CheckRun {
            name: "approval".to_string(),
            state: ChecksState::Pending,
            status: "WAITING".to_string(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: Some("2026-07-21T10:00:00Z".to_string()),
            completed_at: None,
            output_summary: String::new(),
        };
        let running_run = CheckRun {
            name: "test".to_string(),
            state: ChecksState::Pending,
            status: "IN_PROGRESS".to_string(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: Some("2026-07-21T10:00:00Z".to_string()),
            completed_at: None,
            output_summary: String::new(),
        };

        assert_eq!(
            pending_only_run.status_icon(),
            ("‖", crate::ui::theme::blue())
        );
        assert_eq!(running_run.status_icon(), ("○", crate::ui::theme::yellow()));

        pr.check_runs = vec![
            CheckRun {
                name: "lint".to_string(),
                state: ChecksState::Success,
                status: "COMPLETED".to_string(),
                details_url: String::new(),
                conclusion: "SUCCESS".to_string(),
                started_at: None,
                completed_at: None,
                output_summary: String::new(),
            },
            pending_only_run,
        ];
        assert_eq!(
            pr.checks_icon(),
            ("‖ ".to_string(), crate::ui::theme::blue())
        );

        pr.check_runs.push(running_run);
        assert_eq!(
            pr.checks_icon(),
            ("○ ".to_string(), crate::ui::theme::yellow())
        );
    }

    #[test]
    fn checks_icon_uses_aligned_nerd_font_glyphs_in_nerd_mode() {
        use crate::ui::icons::IconMode;
        use unicode_width::UnicodeWidthStr;

        let mut pr = PullRequest::for_test("o", "r", 1);

        pr.checks_state = ChecksState::Success;
        assert_eq!(
            pr.checks_icon_for_mode(IconMode::Nerd),
            ("\u{eab2} ".to_string(), crate::ui::theme::green())
        );

        pr.checks_state = ChecksState::Failure;
        assert_eq!(
            pr.checks_icon_for_mode(IconMode::Nerd),
            ("\u{ea76} ".to_string(), crate::ui::theme::red())
        );

        pr.checks_state = ChecksState::Pending;
        assert_eq!(
            pr.checks_icon_for_mode(IconMode::Nerd),
            ("\u{eabc} ".to_string(), crate::ui::theme::yellow())
        );

        let pending_only_run = CheckRun {
            name: "approval".to_string(),
            state: ChecksState::Pending,
            status: "WAITING".to_string(),
            details_url: String::new(),
            conclusion: String::new(),
            started_at: None,
            completed_at: None,
            output_summary: String::new(),
        };
        assert_eq!(
            pending_only_run.status_icon_for_mode(IconMode::Nerd),
            ("\u{ead1}", crate::ui::theme::blue())
        );
        pr.check_runs = vec![pending_only_run];
        assert_eq!(
            pr.checks_icon_for_mode(IconMode::Nerd),
            ("\u{ead1} ".to_string(), crate::ui::theme::blue())
        );

        pr.checks_state = ChecksState::Unknown;
        pr.check_runs.clear();
        assert_eq!(
            pr.checks_icon_for_mode(IconMode::Nerd),
            ("\u{eb8a} ".to_string(), crate::ui::theme::dark_gray())
        );

        for state in [
            ChecksState::Success,
            ChecksState::Failure,
            ChecksState::Pending,
            ChecksState::Unknown,
        ] {
            pr.checks_state = state;
            let (icon, _) = pr.checks_icon_for_mode(IconMode::Nerd);
            assert_eq!(UnicodeWidthStr::width(icon.as_str()), 2);
        }
    }
}
