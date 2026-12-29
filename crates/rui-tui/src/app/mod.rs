use background_agent::AgentTerminal;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use ratatui_image::picker::Picker;
use tui_textarea::TextArea;

use anyhow::Result;
use syntect::highlighting::Theme;
use tokio::task::JoinHandle;

use crate::config::Config;
use crate::definition::{DefinitionIndex, SymbolOutline};
use crate::event::{Event, EventHandler};
use crate::github;
use crate::inbox::InboxStore;
use crate::local::{self, LocalRepo};
use crate::moved::{MovedCodeMap, detect_moved_code};
use crate::pipeline::ci::CiAnnotationMap;
use crate::pipeline::types::AnnotatedDiff;
use crate::session::SessionStore;
use crate::types::{
    AttentionFilter, CiFilter, CommentSortKey, CommentTarget, CommentThread, CommitRange,
    DensityMode, DiffFile, DiffFilter, DiffFocus, DiffHunk, DiffLine, DiffViewMode, DiffWalkKind,
    DraftFilter, FileCategory, FileListLayoutItem, FileListViewMode, FileSortKey, MergeFocus,
    MergeMethod, PendingReviewComment, PrComment, PrCommentType, PrCommit, PrListScope,
    PrOwnerFilter, PrPanelView, PullRequest, ReviewEvent, ReviewFileCategory, Screen, SortDir,
    SortKey, SubmitFocus, TimelineEntry, filter_whitespace_hunks, walk_diff,
};
pub(crate) use crate::ui::review_view::diff_cursor_maps::{
    DiffCursorMaps, FoldPreviewTarget, MovedJumpTarget,
};
use crate::ui::review_view::render_cache::RenderCache;

/// Decoded image paired with its pixel byte footprint for cache budgeting.
pub struct LoadedImage {
    inner: mat::image::LoadedImage,
    byte_size: usize,
}

impl LoadedImage {
    pub(crate) fn new(source: image::DynamicImage) -> Self {
        let byte_size = source.as_bytes().len();
        Self {
            inner: mat::image::LoadedImage::new(source),
            byte_size,
        }
    }

    pub(crate) fn byte_size(&self) -> usize {
        self.byte_size
    }
}

impl std::ops::Deref for LoadedImage {
    type Target = mat::image::LoadedImage;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl std::ops::DerefMut for LoadedImage {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

mod agent_details;
mod agent_list;
mod agent_list_view;
pub(crate) mod agent_messages;
mod agent_switcher;
mod agent_terminal;
mod agent_terminal_input;
mod agent_terminal_theme;
mod agent_terminal_view;
mod agent_worktree;
mod app_init;
mod app_support;
mod background_agent;
mod code_owners;
mod fetch_remote;
pub(crate) mod file_list;
mod getters;
mod getters_cache;
mod getters_popups;
mod getters_support;
mod getters_ui;
mod getters_visibility;
mod multiplexer;
mod rex_resume;
mod rex_status;
mod run;
pub use run::run_logo_preview;
mod run_actions;
mod run_actions_fetch;
mod run_agent;
mod run_support;
mod run_tasks;
mod run_tick;
mod run_tick_followups;
mod run_tick_results;
pub(crate) mod screen_links;
#[cfg(test)]
mod screenshot_gen;
pub(crate) mod search_query;
pub mod search_state;
mod state_comments;
mod state_definition;
mod state_helpers;
mod state_mentions;
mod state_moved_compare;
pub(crate) use state_moved_compare::MovedComparison;
mod state_navigation;
pub(crate) use state_navigation::ConversationJumpTarget;
mod state_outline;
mod state_references;
mod state_search;
mod state_timeline;
mod state_view;

#[allow(unused_imports)]
pub(crate) use crate::markdown::syntax::{default_theme, find_syntax, resolve_theme, syntax_set};
pub(crate) use crate::types::{
    ContextExpandDirection, ContextExpandTarget, EXPANDED_CONTEXT_STEP, below_context_window,
    expanded_context_range, expanded_context_window,
};
#[allow(unused_imports)]
pub(crate) use app_support::{
    BufferedTerminal, comment_draft_key, copy_to_clipboard, drain_stale_events,
    editor_file_open_args, editor_scratch_args, enter_terminal, format_comment_prompt,
    format_pending_comment_prompts, install_terminal_panic_hook, is_newline_key, leave_terminal,
    lgtm_message, markdown_opener_label, normalize_newlines, open_in_browser,
    open_with_markdown_opener, pending_matches_line, pending_review_comment_from_target,
    pop_keyboard_enhancement, push_keyboard_enhancement, resolve_agent_command,
    resolve_editor_command, textarea_is_empty, textarea_set, textarea_text, thread_matches_line,
};

mod description_summary;
mod key_list;
mod key_list_actions;
mod key_list_filters;
mod key_list_overlays;
mod key_review;
mod key_review_actions;
mod key_review_focus;
mod key_review_links;
mod key_review_prefix;
mod keymap;
mod keys;
mod keys_editing;
mod keys_overlays;
mod keys_search;
mod keys_workflows;
pub(crate) mod label_editor;
mod list_nav;
mod markdown_preview;
mod mouse;
#[cfg(test)]
mod pr_mutation_tick_tests;
mod pr_mutations;
pub(crate) mod pr_sections;
mod remote_control;
pub(crate) mod section_popup;
mod state;

pub(crate) use keymap::{
    HelpCategory, KeyHint, KeymapContext, OverlayState, PendingPrefix, help_entry_matches,
    help_query_tokens, prefix_key, prefix_label,
};

pub use search_state::SearchState;

enum PendingAction {
    FetchDiff(usize),
    FetchDiffAndLocalCheckout(usize),
    RefreshDiff(usize),
    RefreshPrList,
    PostComment,
    PostMergeComment,
    SubmitReview,
    FetchCommitDiff,
    FetchRawDiff,
    LocalCheckout,
    LaunchCheckout,
    LaunchBackgroundAgent(run_agent::AgentTarget),
    ToggleDraft {
        key: (String, String, u64),
        make_draft: bool,
    },
    SetPrLabels {
        key: (String, String, u64),
        labels: Vec<String>,
    },
    ClosePr(Option<(String, String, u64)>),
    MergePr(MergeRequest),
    EnableAutoMerge(MergeRequest),
    DisableAutoMerge {
        key: (String, String, u64),
    },
    ToggleThreadResolved {
        comment_id: u64,
        thread_node_id: String,
        resolved: bool,
    },
    RequestReviewers {
        owner: String,
        repo: String,
        number: u64,
        reviewers: Vec<String>,
        team_reviewers: Vec<String>,
    },
    RerunCi {
        owner: String,
        repo: String,
        details_urls: Vec<String>,
        failed_only: bool,
    },
    UpdateBranch {
        owner: String,
        repo: String,
        number: u64,
        expected_head_sha: String,
    },
    AddReaction {
        owner: String,
        repo: String,
        target: crate::types::ReactionTarget,
        content: String,
    },
    MinimizeComment {
        node_id: String,
    },
    FetchPrByUrl(String, String, u64),
    LocalReload,
    FetchLineCommit,
}

impl PendingAction {
    fn telemetry_name(&self) -> &'static str {
        match self {
            Self::FetchDiff(_) => "fetch_diff",
            Self::FetchDiffAndLocalCheckout(_) => "fetch_diff_and_local_checkout",
            Self::RefreshDiff(_) => "refresh_diff",
            Self::RefreshPrList => "refresh_pr_list",
            Self::PostComment => "post_comment",
            Self::PostMergeComment => "post_merge_comment",
            Self::SubmitReview => "submit_review",
            Self::FetchCommitDiff => "fetch_commit_diff",
            Self::FetchRawDiff => "fetch_raw_diff",
            Self::LocalCheckout => "local_checkout",
            Self::LaunchCheckout => "launch_checkout",
            Self::LaunchBackgroundAgent(_) => "launch_background_agent",
            Self::ToggleDraft { .. } => "toggle_draft",
            Self::SetPrLabels { .. } => "set_pr_labels",
            Self::ClosePr(_) => "close_pr",
            Self::MergePr(_) => "merge_pr",
            Self::EnableAutoMerge(_) => "enable_auto_merge",
            Self::DisableAutoMerge { .. } => "disable_auto_merge",
            Self::ToggleThreadResolved { .. } => "toggle_thread_resolved",
            Self::RequestReviewers { .. } => "request_reviewers",
            Self::RerunCi { .. } => "rerun_ci",
            Self::UpdateBranch { .. } => "update_branch",
            Self::AddReaction { .. } => "add_reaction",
            Self::MinimizeComment { .. } => "minimize_comment",
            Self::FetchPrByUrl(..) => "fetch_pr_by_url",
            Self::LocalReload => "local_reload",
            Self::FetchLineCommit => "fetch_line_commit",
        }
    }

    fn starts_github_mutation(&self) -> bool {
        matches!(
            self,
            Self::PostComment
                | Self::PostMergeComment
                | Self::SubmitReview
                | Self::ToggleDraft { .. }
                | Self::SetPrLabels { .. }
                | Self::ClosePr(_)
                | Self::MergePr(_)
                | Self::EnableAutoMerge(_)
                | Self::DisableAutoMerge { .. }
                | Self::ToggleThreadResolved { .. }
                | Self::RequestReviewers { .. }
                | Self::RerunCi { .. }
                | Self::UpdateBranch { .. }
                | Self::AddReaction { .. }
                | Self::MinimizeComment { .. }
        )
    }

    fn can_queue_github_mutation(&self) -> bool {
        matches!(
            self,
            Self::ToggleDraft { .. }
                | Self::SetPrLabels { .. }
                | Self::MergePr(_)
                | Self::EnableAutoMerge(_)
                | Self::DisableAutoMerge { .. }
                | Self::RequestReviewers { .. }
                | Self::RerunCi { .. }
                | Self::UpdateBranch { .. }
                | Self::AddReaction { .. }
                | Self::MinimizeComment { .. }
        )
    }

    fn uses_diff_task(&self) -> bool {
        matches!(
            self,
            Self::FetchDiff(_)
                | Self::FetchDiffAndLocalCheckout(_)
                | Self::RefreshDiff(_)
                | Self::PostComment
                | Self::PostMergeComment
                | Self::SubmitReview
        )
    }

    fn starts_exclusive_operation(&self) -> bool {
        self.starts_github_mutation()
            || matches!(
                self,
                Self::FetchCommitDiff
                    | Self::FetchDiffAndLocalCheckout(_)
                    | Self::LocalCheckout
                    | Self::LaunchCheckout
                    | Self::LaunchBackgroundAgent(_)
                    | Self::LocalReload
            )
    }
}

struct MergeRequest {
    key: (String, String, u64),
    method: MergeMethod,
    comment: String,
    stack_number: Option<u64>,
    stack_dependents: usize,
    head_ref_name: String,
    stack_sync_pr: Option<(u64, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergePopupMode {
    Single {
        pr: run_tasks::PullRequestKey,
        stack_top: Option<run_tasks::PullRequestKey>,
        merge_stack: bool,
        clear_marks: bool,
    },
    Multiple {
        targets: Vec<run_tasks::PullRequestKey>,
        marked_count: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftConfirmTarget {
    pub(crate) targets: Vec<run_tasks::PullRequestKey>,
    pub(crate) make_draft: bool,
    pub(crate) clear_marks: bool,
}

#[cfg(test)]
mod pending_action_tests {
    use super::PendingAction;

    #[test]
    fn telemetry_name_excludes_action_payloads() {
        let action =
            PendingAction::FetchPrByUrl("secret-owner".to_string(), "private-repo".to_string(), 42);

        assert_eq!(action.telemetry_name(), "fetch_pr_by_url");
    }

    #[test]
    fn github_mutations_are_distinct_from_background_fetches() {
        assert!(PendingAction::PostComment.starts_github_mutation());
        assert!(
            PendingAction::RerunCi {
                owner: String::new(),
                repo: String::new(),
                details_urls: Vec::new(),
                failed_only: true,
            }
            .starts_github_mutation()
        );
        assert!(!PendingAction::FetchDiff(0).starts_github_mutation());
        assert!(!PendingAction::RefreshPrList.starts_github_mutation());
    }

    #[test]
    fn comment_mutations_share_the_diff_task_slot() {
        assert!(PendingAction::PostComment.uses_diff_task());
        assert!(PendingAction::SubmitReview.uses_diff_task());
        assert!(PendingAction::FetchDiff(0).uses_diff_task());
        assert!(
            !PendingAction::ToggleDraft {
                key: ("owner".into(), "repo".into(), 1),
                make_draft: false,
            }
            .uses_diff_task()
        );
    }

    #[test]
    fn local_worktree_changes_are_exclusive_operations() {
        assert!(PendingAction::LocalCheckout.starts_exclusive_operation());
        assert!(PendingAction::LocalReload.starts_exclusive_operation());
        assert!(PendingAction::FetchCommitDiff.starts_exclusive_operation());
        assert!(PendingAction::PostComment.starts_exclusive_operation());
        assert!(!PendingAction::FetchDiff(0).starts_exclusive_operation());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveOperation {
    PostingComment,
    SubmittingReview,
    MergingPullRequest,
    EnablingAutoMerge,
    DisablingAutoMerge,
    ClosingPullRequest,
    ChangingDraftStatus { make_draft: bool },
    UpdatingLabels,
    UpdatingThread { resolved: bool },
    RequestingReview,
    RerunningCi,
    UpdatingBranch,
    AddingReaction,
    MinimizingComment,
    PreparingWorktree,
    PreparingLaunchWorktree,
    LoadingWorktreeDiff,
    RefreshingLocalChanges,
}

impl ActiveOperation {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::PostingComment => "Posting comment",
            Self::SubmittingReview => "Submitting review",
            Self::MergingPullRequest => "Merging PR",
            Self::EnablingAutoMerge => "Enabling Auto Merge",
            Self::DisablingAutoMerge => "Disabling Auto Merge",
            Self::ClosingPullRequest => "Closing PR",
            Self::ChangingDraftStatus { make_draft: true } => "Converting to draft",
            Self::ChangingDraftStatus { make_draft: false } => "Marking as ready",
            Self::UpdatingLabels => "Updating labels",
            Self::UpdatingThread { resolved: true } => "Resolving thread",
            Self::UpdatingThread { resolved: false } => "Reopening thread",
            Self::RequestingReview => "Requesting review",
            Self::RerunningCi => "Rerunning CI",
            Self::UpdatingBranch => "Updating branch",
            Self::AddingReaction => "Adding reaction",
            Self::MinimizingComment => "Minimizing comment",
            Self::PreparingWorktree | Self::PreparingLaunchWorktree => "Preparing worktree",
            Self::LoadingWorktreeDiff => "Loading local diff",
            Self::RefreshingLocalChanges => "Refreshing local changes",
        }
    }

    fn completes_with_diff(self) -> bool {
        matches!(self, Self::PostingComment | Self::SubmittingReview)
    }

    pub(crate) fn blocks_input(self) -> bool {
        matches!(self, Self::LoadingWorktreeDiff)
    }

    fn is_local_checkout(self) -> bool {
        matches!(
            self,
            Self::PreparingWorktree | Self::PreparingLaunchWorktree | Self::LoadingWorktreeDiff
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PostCheckoutAction {
    Agent,
    Editor,
    EditorAtCursor { base_side: bool },
    Shell,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FileListNavItem {
    Conversation,
    Directory(String),
    File(usize),
}

#[derive(Clone)]
enum DiffItemKind {
    HunkHeader,
    DiffLine,
    CommentStart,
    CommentBody,
    PendingCommentStart,
    PendingCommentBody,
}

/// Cache key for the definition index. `diff_idx` is renumbered by whitespace
/// filtering, so an index built in one mode is wrong in the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DefinitionIndexKey {
    file_version: usize,
    ignore_whitespace: bool,
}

pub(crate) use getters_popups::PreviewCodeLine;

/// Where a `gd` / `gD` candidate lives: inside the PR diff or in the local workspace/worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DefinitionTarget {
    Diff(MovedJumpTarget),
    Workspace { path: String, line: u64 },
}

/// One row of the `gd` candidate popup.
#[derive(Debug, Clone)]
pub(crate) struct DefinitionCandidate {
    pub(crate) symbol: String,
    pub(crate) kind: &'static str,
    pub(crate) path: String,
    pub(crate) new_line: u64,
    pub(crate) target: DefinitionTarget,
}

/// One row of the `gr` candidate popup.
///
/// No `kind` field: a reference site has no declaration keyword the way a
/// `DefinitionCandidate` does.
#[derive(Debug, Clone)]
pub(crate) struct ReferenceCandidate {
    pub(crate) symbol: String,
    pub(crate) path: String,
    pub(crate) new_line: u64,
    pub(crate) target: MovedJumpTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeaveReview {
    Screen,
    ReviewMode,
    App,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingClusterJump {
    First,
    Last,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PendingFoldAnchor {
    file_index: usize,
    diff_idx: usize,
    viewport_row: usize,
    queued_generation: u64,
}

struct DiffPosition {
    file_index: usize,
    scroll: usize,
    cursor: usize,
    h_scroll: usize,
}

struct DiffCacheEntry {
    files: Vec<DiffFile>,
    moved_code: MovedCodeMap,
    comments: Arc<HashMap<String, Vec<crate::types::CommentThread>>>,
    pr_comments: Arc<Vec<PrComment>>,
    comments_loaded: bool,
    head_sha: String,
    pr_node_id: Option<String>,
    ci_annotation_map: CiAnnotationMap,
}

impl DiffCacheEntry {
    fn matches_head(&self, head_oid: &str) -> bool {
        !head_oid.is_empty() && self.head_sha == head_oid
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CiLogRequest {
    pub(crate) key: String,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) details_url: String,
    pub(crate) check_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UrlSelectorAction {
    OpenUrl(String),
    OpenInMarkdownViewer(String),
    SelectCommit(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UrlSelectorItem {
    pub label: String,
    pub display_value: String,
    pub action: UrlSelectorAction,
}

pub use crate::ui::review_view::syntax::FileHighlights;

pub use crate::hash_str;

pub(crate) struct LruCache<K: Eq + Hash + Clone, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    capacity: usize,
}

impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        if self.map.contains_key(key) {
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.clone());
            self.map.get(key)
        } else {
            None
        }
    }

    fn insert(&mut self, key: K, value: V) -> Option<K> {
        let mut evicted = None;
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        } else if self.order.len() >= self.capacity
            && let Some(old) = self.order.pop_front()
        {
            self.map.remove(&old);
            evicted = Some(old);
        }
        self.order.push_back(key.clone());
        self.map.insert(key, value);
        evicted
    }

    fn remove(&mut self, key: &K) -> Option<V> {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.map.remove(key)
    }

    fn contains_key(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Look up without promoting the entry. For callers that only hold `&self`.
    pub(crate) fn peek(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    /// Promotes, like `get` — an entry being drawn every frame must not be the
    /// first one evicted.
    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if self.map.contains_key(key) {
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.clone());
        }
        self.map.get_mut(key)
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
        self.map.iter_mut()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

#[cfg(test)]
mod lru_tests {
    use super::LruCache;

    #[test]
    fn insert_past_capacity_evicts_the_least_recently_used() {
        let mut cache: LruCache<&str, usize> = LruCache::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        // Touch "a" so "b" becomes the least recently used.
        assert_eq!(cache.get(&"a"), Some(&1));

        let evicted = cache.insert("c", 3);

        assert_eq!(evicted, Some("b"));
        assert_eq!(cache.len(), 2);
        assert!(cache.contains_key(&"a"));
        assert!(cache.contains_key(&"c"));
    }

    #[test]
    fn peek_does_not_change_the_eviction_order() {
        let mut cache: LruCache<&str, usize> = LruCache::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        assert_eq!(cache.peek(&"a"), Some(&1));

        assert_eq!(cache.insert("c", 3), Some("a"));
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct AnnotatedDiffKey {
    file_index: usize,
    file_version: usize,
    comments_version: usize,
    ci_version: usize,
    ignore_whitespace: bool,
    show_comments: bool,
    hide_resolved: bool,
    review_mode: bool,
    adaptive_context: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct BreadcrumbKey {
    file_index: usize,
    file_version: usize,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct UnifiedTotalKey {
    file_index: usize,
    file_version: usize,
    comments_version: usize,
    hide_resolved: bool,
    show_comments: bool,
    ignore_whitespace: bool,
    wrap_width: usize,
    code_wrap_width: Option<usize>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct SideBySideTotalKey {
    annotation: AnnotatedDiffKey,
    panel_width: u16,
    wrap_lines: bool,
}

type FileListCounts = Arc<Vec<(usize, usize)>>;
type CachedDiffItems = (usize, usize, usize, Arc<Vec<DiffItemKind>>);

#[derive(Clone, PartialEq, Eq, Hash)]
struct FileListCountsKey {
    file_version: usize,
    ignore_whitespace: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FileSignalKey {
    file_version: usize,
    ignore_whitespace: bool,
}

/// Keyed on content as well as `file_version`, which viewed marks also bump.
struct PrSubstitutionsCache {
    key: FileSignalKey,
    content_fingerprint: u64,
    value: Arc<crate::pipeline::substitution::PrSubstitutions>,
}

struct ReviewOverviewCache {
    key: FileSignalKey,
    content_fingerprint: u64,
    edges: Rc<Vec<(usize, usize)>>,
    value: Arc<crate::review_overview::ReviewOverview>,
}

struct ControlContextCache {
    file_version: usize,
    file_index: usize,
    source_root: Option<PathBuf>,
    path: String,
    by_line: HashMap<u64, String>,
}

struct VisiblePrsCache {
    search_query: String,
    ci_filter: CiFilter,
    draft_filter: DraftFilter,
    hide_muted: bool,
    pr_owner_filter: PrOwnerFilter,
    pr_list_scope: PrListScope,
    show_pr_history: bool,
    attention_filter: AttentionFilter,
    sort_key: SortKey,
    sort_dir: SortDir,
    pr_version: usize,
    awaiting_input_agents: Vec<usize>,
    value: Rc<Vec<usize>>,
    collapsed_groups: Rc<Vec<CollapsedPrGroup>>,
    list_rows: Rc<Vec<pr_sections::PrListRow>>,
}

/// A folded group section: only its header is drawn, after `before` visible rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollapsedPrGroup {
    pub name: String,
    pub count: usize,
    pub before: usize,
}

/// File dependency graph for the current diff.
///
/// Building it re-reads and re-parses every changed file, so it must not be
/// rebuilt for state it does not depend on. It is a function of the file paths,
/// diff content, and source root — not of `file_version`, which changes whenever
/// a file is marked viewed.
struct ImportEdgesCache {
    paths: Vec<String>,
    source_root: Option<PathBuf>,
    content_fingerprint: u64,
    fast_file_version: Option<usize>,
    fast_files_ptr: usize,
    fast_files_len: usize,
    value: Rc<Vec<(usize, usize)>>,
}

struct VisibleFilesCache {
    search_query: String,
    diff_filter: DiffFilter,
    language_filter: Option<String>,
    hide_generated: bool,
    hide_viewed: bool,
    ignore_whitespace: bool,
    collapsed_version: usize,
    file_sort_key: FileSortKey,
    file_sort_dir: SortDir,
    file_list_view_mode: FileListViewMode,
    file_version: usize,
    /// Root used for full-source import resolution (worktree / local).
    related_source_root: Option<PathBuf>,
    value: Rc<Vec<usize>>,
}

struct FileListLayoutCache {
    file_version: usize,
    collapsed_version: usize,
    view_mode: FileListViewMode,
    visible_files: Rc<Vec<usize>>,
    show_dir_headers: bool,
    layout: Rc<Vec<FileListLayoutItem>>,
}

pub(crate) struct BgAnnotationRequest {
    pub pipeline_context: crate::pipeline::model::PipelineContext,
    pub key: AnnotatedDiffKey,
    pub breadcrumb_key: BreadcrumbKey,
    pub cached_breadcrumbs: Option<Arc<Vec<Option<String>>>>,
    pub hunks: Vec<DiffHunk>,
    pub moved_code: MovedCodeMap,
    pub pr_substitutions: crate::pipeline::substitution::PrSubstitutions,
    pub file_index: usize,
    pub threads: Vec<CommentThread>,
    pub pending: Vec<PendingReviewComment>,
    pub file_path: String,
    pub is_test_file: bool,
    pub hide_resolved: bool,
    pub ci_map: CiAnnotationMap,
    pub adaptive_context: bool,
    pub worktree_path: Option<PathBuf>,
}

pub struct App {
    pipeline_context: crate::pipeline::model::PipelineContext,
    running: bool,
    screen: Screen,
    pull_requests: Vec<PullRequest>,
    selected_index: usize,
    focused_pr_group: Option<String>,
    section_popup: Option<section_popup::SectionPopup>,
    fetch_remote_popup: Option<fetch_remote::FetchRemotePopup>,
    selected_fetch_remote: Option<String>,
    pr_list_state: RefCell<ratatui::widgets::ListState>,
    loading: bool,
    diff_files: Vec<DiffFile>,
    changed_files: HashSet<String>,
    local_file_fingerprints: HashMap<String, u64>,
    diff_file_index: usize,
    diff_scroll: usize,
    diff_cursor: usize,
    diff_h_scroll: usize,
    moved_comparison: Option<MovedComparison>,
    diff_loading: bool,
    comments_loaded: bool,
    error_message: Option<String>,
    error_scroll: usize,
    error_log: VecDeque<String>,
    error_log_open: bool,
    pending_action: Option<PendingAction>,
    queued_github_mutations: VecDeque<PendingAction>,
    /// Full diff of previously visited PRs. Bounded: each entry holds every
    /// file of a PR, so an unbounded map grows for as long as the process runs.
    diff_cache: LruCache<(String, String, u64), DiffCacheEntry>,
    diff_view_mode: DiffViewMode,
    diff_focus: DiffFocus,
    review_sidebar_open: bool,
    diff_ignore_whitespace: bool,
    diff_filter: DiffFilter,
    diff_filter_popup: bool,
    diff_filter_popup_index: usize,
    language_filter: Option<String>,
    language_filter_popup: bool,
    language_filter_popup_index: usize,
    language_filter_popup_options: Vec<Option<String>>,
    diff_count_prefix: Option<usize>,
    pending_prefix: Option<PendingPrefix>,
    pending_prefix_show_at: Option<std::time::Instant>,
    tick_count: usize,
    fold_preview_candidate: Option<FoldPreviewTarget>,
    fold_preview_elapsed_ticks: usize,
    fold_preview_target: Option<FoldPreviewTarget>,
    pr_node_id: Option<String>,
    hide_viewed: bool,
    hide_generated: bool,
    file_sort_key: FileSortKey,
    file_sort_dir: SortDir,
    file_list_view_mode: FileListViewMode,
    search: SearchState,
    suspended_list_search_query: Option<String>,
    diff_search: SearchState,
    sort_key: SortKey,
    sort_dir: SortDir,
    ci_filter: CiFilter,
    draft_filter: DraftFilter,
    draft_filter_popup: bool,
    draft_filter_popup_index: usize,
    list_action_popup: bool,
    list_action_popup_index: usize,
    list_action_search: String,
    list_action_searching: bool,
    label_editor: Option<label_editor::LabelEditorPopup>,
    repo_labels_cache: HashMap<(String, String), Vec<crate::types::PrLabel>>,
    pending_repo_labels_fetch: Option<(String, String)>,
    pr_owner_filter: PrOwnerFilter,
    attention_filter: AttentionFilter,
    attention_filter_popup: bool,
    attention_filter_popup_index: usize,
    diff_comments: Arc<HashMap<String, Vec<CommentThread>>>,
    comment_id_index: HashMap<u64, (String, usize)>,
    pr_comments: Arc<Vec<PrComment>>,
    pr_panel_view: PrPanelView,
    description_source_visible: bool,
    show_line_comments: bool,
    hide_resolved_comments: bool,
    comment_editing: bool,
    comment: TextArea<'static>,
    comment_target: CommentTarget,
    editing_pending_comment: Option<(usize, PendingReviewComment)>,
    review: rui_core::review::ReviewSession,
    agent_draft_ids: HashSet<u64>,
    launch_editor: bool,
    launch_agent: bool,
    attach_background_agent: Option<String>,
    detach_background_agent: Option<String>,
    agent_terminal: RefCell<Option<agent_terminal::AgentTerminal>>,
    agent_terminal_notify: Arc<tokio::sync::Notify>,
    background_agent_window_requested: bool,
    available_background_agents: HashSet<String>,
    background_agent_states: HashMap<String, String>,
    window_attached_background_agents: HashSet<String>,
    repo_status: Option<rui_core::repo_status::RepoStatusWriter>,
    control_socket: Option<remote_control::ControlSocket>,
    merged_background_agents: HashSet<String>,
    launch_editor_in_worktree: bool,
    launch_shell_in_worktree: bool,
    active_operation: Option<ActiveOperation>,
    local_checkout_operation: Option<ActiveOperation>,
    comment_post_flash_pending: bool,
    operation_progress: std::sync::Arc<std::sync::Mutex<String>>,
    post_checkout_action: Option<PostCheckoutAction>,
    /// PR a launch checkout was started for. Input stays available while it
    /// runs, so the result is dropped if the user has moved to another PR.
    launch_checkout_pr: Option<run_tasks::PullRequestKey>,
    /// PR whose local diff checkout is being prepared.
    local_checkout_pr: Option<run_tasks::PullRequestKey>,

    submit_popup: bool,
    submit: TextArea<'static>,
    submit_event: ReviewEvent,
    submit_focus: SubmitFocus,
    flash_message: Option<(String, usize)>,
    pending_terminal_alerts: Vec<String>,
    agent_messages: Vec<agent_messages::AgentMessage>,
    agent_messages_open: bool,
    agent_messages_scroll: usize,
    diff_position_cache: HashMap<(String, String, u64), DiffPosition>,
    comment_etag: Option<String>,
    code_owner_status: Option<code_owners::CodeOwnerStatus>,
    last_etag_check: usize,
    ci_summary_refresh: bool,
    last_pr_list_refresh: usize,
    pr_list_refresh_after: usize,
    pr_list_fetched_at: u64,
    pr_list_scope: PrListScope,
    show_pr_history: bool,
    stashed_open_pr_list: Option<(PrListScope, Vec<PullRequest>, u64)>,
    stashed_history_pr_list: Option<(Vec<PullRequest>, u64)>,
    pr_status_generation: usize,
    pr_mutation_revision: usize,
    local_pr_mutations: Vec<crate::types::PrMutation>,
    pr_list_refresh_pending: bool,
    pr_list_full_refresh_requested: bool,
    bg_refreshing: bool,
    collapsed_dirs: HashSet<String>,
    focused_dir: Option<String>,
    comment_selection_anchor: Option<usize>,
    pr_panel_total_lines: Cell<usize>,
    conversation_row_texts: RefCell<Vec<String>>,
    ci_line_to_run: RefCell<Vec<Option<usize>>>,
    conv_quote_map: RefCell<Vec<Option<(String, String)>>>,
    conv_reply_map: RefCell<Vec<Option<u64>>>,
    conv_media_map: RefCell<Vec<Option<String>>>,
    conv_image_positions: RefCell<Vec<mat::ImagePlacement>>,
    conv_image_index: usize,
    conv_reaction_map: RefCell<Vec<Option<crate::types::ReactionTarget>>>,
    conv_jump_map: RefCell<Vec<Option<ConversationJumpTarget>>>,
    change_map_expanded: Cell<bool>,
    reaction_selector_open: bool,
    reaction_selector_index: usize,
    reaction_selector_target: Option<crate::types::ReactionTarget>,
    ci_success_collapsed: bool,
    ci_success_summary_line: Cell<usize>,
    pr_version: usize,
    file_version: usize,
    collapsed_version: usize,
    comments_version: usize,
    /// Bumped when `ci_annotation_map` changes so annotated-diff cache invalidates.
    ci_version: usize,
    cached_visible_prs: RefCell<Option<VisiblePrsCache>>,
    cached_visible_files: RefCell<Option<VisibleFilesCache>>,
    cached_file_list_layout: RefCell<Option<FileListLayoutCache>>,
    file_list_preparing: Cell<bool>,
    cached_import_edges: RefCell<Option<ImportEdgesCache>>,
    /// Set when the import graph was skipped for being too large, so the tick
    /// loop can say so instead of silently changing how Deps sorts.
    import_graph_skipped: Cell<bool>,
    cached_annotated_diff: RefCell<LruCache<AnnotatedDiffKey, Arc<AnnotatedDiff>>>,
    cached_unified_total: RefCell<LruCache<UnifiedTotalKey, usize>>,
    cached_file_list_counts: RefCell<LruCache<FileListCountsKey, FileListCounts>>,
    cached_has_whitespace_hunks: RefCell<Option<(usize, Arc<Vec<bool>>)>>,
    cached_pr_substitutions: RefCell<Option<PrSubstitutionsCache>>,
    cached_review_overview: RefCell<Option<ReviewOverviewCache>>,
    cached_control_context: RefCell<Option<ControlContextCache>>,
    cached_file_signal:
        RefCell<LruCache<FileSignalKey, Arc<Vec<Option<crate::pipeline::density::FileSignal>>>>>,
    cached_breadcrumbs: RefCell<LruCache<BreadcrumbKey, Arc<Vec<Option<String>>>>>,
    cached_sbs_total: RefCell<LruCache<SideBySideTotalKey, usize>>,
    cached_markdown_block_lines: RefCell<LruCache<(u64, usize, usize), usize>>,
    cached_markdown_block_last_lines: RefCell<LruCache<(u64, usize), usize>>,
    cached_diff_items: RefCell<Option<CachedDiffItems>>,
    session_user_colors: RefCell<HashMap<String, ratatui::style::Color>>,
    session_user_colors_key: RefCell<Option<(Rc<Vec<usize>>, usize)>>,
    cached_terminal_size: Cell<Option<(u16, u16)>>,
    screen_links: RefCell<screen_links::ScreenLinkMap>,
    #[cfg(test)]
    last_opened_url: RefCell<Option<String>>,
    pr_commits: Vec<PrCommit>,
    timeline: Vec<TimelineEntry>,
    commit_range: CommitRange,
    commit_selector_open: bool,
    commit_selector_index: usize,
    line_commit_popup_open: bool,
    line_commit: Option<PrCommit>,
    line_commit_loading: bool,
    /// (path, added, content, line) pending resolve for `gb`.
    line_commit_query: Option<crate::line_commit::LineCommitQuery>,
    commit_diff_files: Option<Vec<DiffFile>>,
    moved_code: MovedCodeMap,
    commit_moved_code: Option<MovedCodeMap>,
    generated_patterns: Vec<(String, bool)>,
    documentation_patterns: Vec<(String, bool)>,
    base_sha: Option<String>,
    help_open: bool,
    help_query: String,
    help_search_editing: bool,
    help_scroll: Cell<usize>,
    help_selected: usize,
    help_follow_selection: Cell<bool>,
    help_tab: usize,
    help_viewport: Cell<usize>,
    help_max_scroll: Cell<usize>,
    task_log_open: bool,
    task_log_follow: bool,
    task_log_scroll: usize,
    task_log_arm_top: bool,
    task_log_viewport: Cell<usize>,
    task_log_max_scroll: Cell<usize>,
    file_list_scroll: Cell<usize>,
    comment_preview: bool,
    mention_active: bool,
    mention_candidates: Vec<String>,
    mention_index: usize,
    comment_list_open: bool,
    comment_list_index: usize,
    comment_list_scroll: usize,
    comment_list_filter: CommentListFilter,
    comment_list_sort_key: CommentSortKey,
    comment_list_sort_dir: SortDir,
    comment_detail_max_scroll: Cell<usize>,
    comment_detail_max_scroll_index: Cell<usize>,
    discussion_list_h_scroll: usize,
    discussion_list_scroll: Cell<usize>,
    discussion_pane_focus: DiscussionPaneFocus,
    ci_popup_open: bool,
    ci_popup_index: usize,
    ci_search: SearchState,
    ci_annotation_scroll: usize,
    /// Cursor line within the CI detail pane (absolute index into rendered detail lines).
    ci_detail_cursor: Cell<usize>,
    /// After fold toggles, snap cursor to this group's header on next render.
    ci_detail_pending_focus_group: Cell<Option<u32>>,
    ci_detail_pending_scroll: Cell<Option<usize>>,
    ci_detail_end_offset: Cell<Option<usize>>,
    ci_detail_max_scroll: Cell<usize>,
    ci_detail_max_scroll_index: Cell<usize>,
    popup_list_scroll: Cell<usize>,
    popup_list_rows: Cell<usize>,
    markdown_preview_open: bool,
    markdown_details_toggled: HashSet<crate::markdown::details::DetailsKey>,
    markdown_details_rows: RefCell<HashMap<usize, crate::markdown::details::DetailsKey>>,
    markdown_details_popup_rows: RefCell<HashMap<usize, crate::markdown::details::DetailsKey>>,
    markdown_details_popup_lines: Cell<usize>,
    markdown_preview_path: String,
    markdown_preview_content: String,
    markdown_preview_source: markdown_preview::MarkdownPreviewSource,
    /// Wrapped preview lines keyed by content hash + width (rebuild only on miss).
    markdown_preview_lines_cache: RefCell<Option<markdown_preview::MarkdownPreviewLinesCache>>,
    /// Fully rendered CI log body for the active fold/width (skip ANSI re-render on scroll).
    ci_log_render_cache: RefCell<Option<crate::ui::review_view::ci_log::CiLogRenderCache>>,
    global_search_results: Vec<(usize, usize, String)>,
    global_search_open: bool,
    global_search_index: usize,
    last_review_sha: Option<String>,
    image_viewer_url: Option<String>,
    image_picker: Option<Option<Picker>>,
    image_cache: RefCell<ImageCache>,
    image_fetch_queue: RefCell<Vec<state_view::ImageFetchRequest>>,
    /// URLs whose image was drawn in the frame currently being rendered.
    images_rendered: RefCell<std::collections::HashSet<String>>,
    /// URLs protected from cache eviction while visible or laid out in the active frame.
    images_protected: RefCell<std::collections::HashSet<String>>,
    /// URLs with a download in flight. Kept outside the LRU so that evicting a
    /// `Loading` entry cannot spawn the same download again on every redraw.
    images_in_flight: RefCell<std::collections::HashSet<String>>,
    /// Fetches spent per URL. Also outside the LRU: a conversation with more
    /// images than the cache holds would otherwise lose the count of a dead
    /// URL and go back to asking for it for the rest of the session.
    image_fetch_attempts: RefCell<HashMap<String, u8>>,
    snippet_cache: RefCell<LruCache<String, SnippetState>>,
    snippet_fetch_queue: RefCell<Vec<String>>,
    ci_log_cache: RefCell<LruCache<String, CiLogState>>,
    ci_log_fetch_queue: RefCell<Vec<CiLogRequest>>,
    /// Per check `details_url`, how CI log groups are expanded.
    ci_log_fold: RefCell<HashMap<String, crate::ui::review_view::ci_log::CiLogFoldState>>,
    /// Parsed CI log trees keyed by `details_url` (avoids re-parsing every frame).
    ci_log_document_cache:
        RefCell<LruCache<String, Arc<crate::ui::review_view::ci_log::CiLogDocument>>>,
    /// Parallel to the last rendered CI detail lines (for fold toggles).
    ci_log_line_meta: Cell<Vec<crate::ui::review_view::ci_log::CiLogLineMeta>>,
    ci_log_smart_expanded: Cell<HashSet<u32>>,
    ci_log_all_group_ids: Cell<HashSet<u32>>,
    /// URLs whose freshly loaded logs should autoscroll to the first issue once.
    ci_log_autoscroll_pending: RefCell<HashSet<String>>,
    raw_diff_cache: Option<HashMap<String, DiffFile>>,
    raw_diff_loading: bool,
    muted_prs: HashSet<u64>,
    pr_groups: crate::types::PrGroups,
    cached_review_file_categories: RefCell<Option<(usize, Rc<Vec<ReviewFileCategory>>)>>,
    hide_muted: bool,
    local_repo: LocalRepo,
    /// Worktree paths paired with their branch; the branch says a worktree
    /// exists for a pull request.
    local_worktrees: Vec<(PathBuf, String)>,
    worktree_path: Option<PathBuf>,
    editor_file_path: Option<(PathBuf, u64)>,
    render_cache: RefCell<RenderCache>,
    jump_list: Vec<(usize, usize)>,
    jump_list_pos: usize,
    session_store: SessionStore,
    inbox_store: InboxStore,
    config: Config,
    description_summary: Option<description_summary::DescriptionSummary>,
    ci_annotation_map: CiAnnotationMap,
    expanded_ranges: std::collections::HashMap<(usize, ContextExpandTarget), Vec<String>>,
    review_summary_open: bool,
    review_summary_selected: usize,
    review_summary_scroll: Cell<usize>,
    draft_confirm: bool,
    draft_confirm_target: Option<DraftConfirmTarget>,
    close_confirm: bool,
    close_confirm_target: Option<run_tasks::PullRequestKey>,
    background_agent_stop_target: Option<(String, u64)>,
    leave_review_confirm: Option<LeaveReview>,
    rerequest_confirm: bool,
    merge_popup: bool,
    merge_popup_posts_comment: bool,
    merge_popup_target: Option<run_tasks::PullRequestKey>,
    merge_popup_mode: Option<MergePopupMode>,
    merge: TextArea<'static>,
    merge_method: MergeMethod,
    merge_focus: MergeFocus,
    url_selector_open: bool,
    url_selector_urls: Vec<UrlSelectorItem>,
    url_selector_index: usize,
    url_selector_search: String,
    url_selector_searching: bool,
    definition_selector_open: bool,
    definition_selector_items: Vec<DefinitionCandidate>,
    definition_selector_index: usize,
    /// Symbol → definition sites, built lazily from the diff on the first `gd`.
    /// Keyed by the inputs that renumber `diff_idx`.
    definition_index: RefCell<Option<(DefinitionIndexKey, Arc<DefinitionIndex>)>>,
    reference_selector_open: bool,
    reference_selector_items: Vec<ReferenceCandidate>,
    reference_selector_index: usize,
    symbol_outline_open: bool,
    symbol_outline_items: Vec<SymbolOutline>,
    symbol_outline_index: usize,
    symbol_outline_search: SearchState,
    owner_filter_popup: bool,
    owner_filter_popup_index: usize,
    owner_filter_popup_pending: crate::types::PrOwnerFilter,
    ci_filter_popup: bool,
    ci_filter_popup_index: usize,
    ci_filter_popup_pending: CiFilter,
    show_whitespace: bool,
    diff_wrap_lines: bool,
    adaptive_context: bool,
    /// Expanded adaptive-fold runs keyed by (file_index, annotated line start).
    adaptive_fold_expanded: HashSet<(usize, usize)>,
    /// Maps cursor_idx → (file_index, run_start) for adaptive fold placeholders and expanded runs.
    adaptive_fold_cursor_map: RefCell<Arc<HashMap<usize, (usize, usize)>>>,
    density_mode: DensityMode,
    /// Expanded density-fold runs keyed by (file_index, annotated line start).
    density_fold_expanded: HashSet<(usize, usize)>,
    /// Maps cursor_idx → (file_index, run_start) for density fold placeholders.
    density_fold_cursor_map: RefCell<Arc<HashMap<usize, (usize, usize)>>>,
    indent_fold_expanded: HashSet<(usize, usize)>,
    /// Maps cursor_idx → (file_index, block_start) for indent-only fold blocks.
    /// Updated during rendering so key handlers can look up fold at cursor.
    indent_fold_cursor_map: RefCell<Arc<HashMap<usize, (usize, usize)>>>,
    /// Maps cursor_idx → the actual folded placeholder under the cursor.
    /// Kept separate from the fold maps used by `zX` on expanded lines.
    fold_preview_cursor_map: RefCell<Arc<HashMap<usize, FoldPreviewTarget>>>,
    /// Maps a collapsed density row to the representative diff line it displays.
    fold_anchor_cursor_map: RefCell<Arc<HashMap<usize, (usize, usize)>>>,
    /// Maps cursor_idx → hunk_index for hunk headers.
    /// Updated during rendering so expand/collapse context can find the correct hunk.
    hunk_header_cursor_map: RefCell<Arc<HashMap<usize, usize>>>,
    /// Maps cursor_idx → targeted hunk and direction (above/below) for `zx` / `zX`.
    context_expand_cursor_map: RefCell<Arc<HashMap<usize, ContextExpandTarget>>>,
    /// Maps cursor_idx → expanded context target for rendered expanded rows.
    /// Updated during rendering so repeated `zx` / `zX` targets the same expanded region.
    expanded_context_cursor_map: RefCell<Arc<HashMap<usize, ContextExpandTarget>>>,
    /// Maps cursor_idx → CommentTarget, built during rendering.
    cursor_comment_targets: RefCell<Arc<Vec<CommentTarget>>>,
    /// Maps cursor_idx → LEFT-side CommentTarget in side-by-side mode.
    cursor_left_comment_targets: RefCell<Arc<Vec<CommentTarget>>>,
    /// Maps cursor_idx → ReactionTarget, built during rendering.
    cursor_reaction_targets: RefCell<Arc<Vec<Option<crate::types::ReactionTarget>>>>,
    /// Maps cursor_idx → moved-code jump target, built during rendering.
    cursor_moved_targets: RefCell<Arc<Vec<Option<MovedJumpTarget>>>>,
    /// Maps diff_idx → cursor_idx for the currently rendered file.
    diff_line_cursor_map: RefCell<Arc<HashMap<usize, usize>>>,
    /// Sorted cursor rows where cluster headers start in the current file view.
    cluster_cursor_rows: RefCell<Arc<Vec<usize>>>,
    /// Bumped whenever cluster cursor rows are published by a render pass.
    cluster_rows_generation: Cell<u64>,
    pending_moved_jump: Option<MovedJumpTarget>,
    /// Representative diff line and viewport row, resolved after the next `zx` redraw.
    pending_fold_anchor: Option<PendingFoldAnchor>,
    /// Same shape as `pending_moved_jump`, but resolved by its own pass: a
    /// `gd`/`gr` target often sits on a folded context line, so its resolver
    /// gives up after a render instead of waiting forever like the moved-code
    /// one. The u64 is the cluster_rows_generation observed when the jump was
    /// queued. Shared by both `gd` and `gr`: only one such jump can be pending
    /// at a time, and the two features have identical wait semantics.
    pending_diff_jump: Option<(MovedJumpTarget, u64)>,
    /// After switching files for cluster navigation, land on first/last cluster.
    /// The u64 is the cluster_rows_generation observed when the jump was queued;
    /// resolve waits until a later render publishes rows.
    pending_cluster_jump: Option<(PendingClusterJump, u64)>,
    url_input_popup: bool,
    url_input: TextArea<'static>,
    agent_instruction_popup: bool,
    agent_instruction: TextArea<'static>,
    agent_instruction_launch_target: Option<run_agent::AgentTarget>,
    worktree_agent_launch_target: Option<agent_list::WorktreeAgentTarget>,
    repo_agent_one_shot_prompt: bool,
    one_shot_repo_agent_pending: Option<String>,
    one_shot_repo_agent_running: bool,
    agent_list: agent_list::AgentList,
    local_mode: bool,
    local_diff_mode: local::LocalDiffMode,
    local_file_watcher: Option<local::LocalFileWatcher>,
    /// Signalled on SIGTERM / SIGHUP so the run loop exits through its cleanup.
    shutdown_notify: Arc<tokio::sync::Notify>,
    /// True once SIGTERM / SIGHUP arrived, so OSC 7577 keeps the resume record.
    terminated_by_signal: Arc<std::sync::atomic::AtomicBool>,
    local_reload_requested: bool,
    startup_pr_mode: bool,
    startup_pr_target: Option<(String, String, u64)>,
    resume_cwd: Option<PathBuf>,
    marked_prs: HashSet<usize>,
    bg_annotation_queue: Vec<BgAnnotationRequest>,
    annotation_computing: RefCell<HashSet<AnnotatedDiffKey>>,
    cached_file_highlights: RefCell<LruCache<AnnotatedDiffKey, Arc<FileHighlights>>>,
    list_h_scroll: usize,
    list_h_scroll_max: Cell<usize>,
    theme: Theme,
    rex_status_sent:
        Option<std::collections::BTreeMap<Option<String>, crate::rex_status::ProgramStatusReport>>,
    rex_status_epoch: u64,
    rex_resume_sent: Option<crate::rex_resume::ResumeTarget>,
    rex_resume_epoch: u64,
    rex_resume_last_time: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiscussionPaneFocus {
    List,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommentListFilter {
    #[default]
    All,
    Inline,
    Pr,
    Reviews,
}

impl CommentListFilter {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Inline,
            Self::Inline => Self::Pr,
            Self::Pr => Self::Reviews,
            Self::Reviews => Self::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Inline => "Inline",
            Self::Pr => "PR",
            Self::Reviews => "Reviews",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommitReviewBadge {
    pub author: String,
    pub state: crate::types::ReviewerState,
}

#[derive(Debug, Clone, Copy)]
pub enum CommentListItem<'a> {
    Thread(&'a CommentThread),
    PrComment(&'a PrComment),
}

impl<'a> CommentListItem<'a> {
    pub fn timestamp(&self) -> &str {
        match self {
            Self::Thread(thread) => thread
                .comments
                .first()
                .map(|c| c.created_at.as_str())
                .unwrap_or(""),
            Self::PrComment(comment) => comment.created_at.as_str(),
        }
    }

    pub fn updated_at(&self) -> &str {
        match self {
            Self::Thread(thread) => thread
                .comments
                .iter()
                .map(|c| c.created_at.as_str())
                .max()
                .unwrap_or(""),
            Self::PrComment(comment) => comment.created_at.as_str(),
        }
    }

    pub(super) fn unresolved_rank(&self) -> u8 {
        match self {
            Self::Thread(thread) => {
                let minimized =
                    !thread.comments.is_empty() && thread.comments.iter().all(|c| c.is_minimized);
                if thread.is_resolved || minimized {
                    3
                } else if thread.is_outdated {
                    1
                } else {
                    0
                }
            }
            Self::PrComment(comment) => {
                if comment.is_minimized {
                    3
                } else {
                    2
                }
            }
        }
    }
}

pub enum ImageState {
    /// Previous fetch attempts let the caller keep retry placeholders compact.
    Loading {
        attempts: u8,
    },
    Loaded(Box<LoadedImage>),
    /// Remote URL turned out to be video; show a placeholder, not pixels.
    Video,
    Failed {
        /// Tick after which the fetch may be tried again.
        retry_after: usize,
    },
}

impl ImageState {
    pub(crate) fn byte_size(&self) -> usize {
        match self {
            Self::Loaded(loaded) => loaded.byte_size(),
            Self::Loading { .. } | Self::Video | Self::Failed { .. } => 0,
        }
    }
}

/// Decoded pixel memory budget for cached images (64 MiB).
pub(crate) const IMAGE_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Upper bound on total image cache entries (including Loading/Failed/Video markers).
pub(crate) const IMAGE_CACHE_MAX_ENTRIES: usize = 2048;

struct ImageCacheEntry {
    state: ImageState,
    last_used: u64,
}

pub(crate) struct ImageCache {
    map: HashMap<String, ImageCacheEntry>,
    clock: u64,
    max_bytes: usize,
    max_entries: usize,
}

impl ImageCache {
    pub(crate) fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            clock: 0,
            max_bytes,
            max_entries,
        }
    }

    fn next_clock(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, key: &str) -> Option<&ImageState> {
        let tick = self.next_clock();
        self.map.get_mut(key).map(|entry| {
            entry.last_used = tick;
            &entry.state
        })
    }

    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut ImageState> {
        let tick = self.next_clock();
        self.map.get_mut(key).map(|entry| {
            entry.last_used = tick;
            &mut entry.state
        })
    }

    pub(crate) fn peek(&self, key: &str) -> Option<&ImageState> {
        self.map.get(key).map(|entry| &entry.state)
    }

    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    #[cfg(test)]
    pub(crate) fn remove(&mut self, key: &str) -> Option<ImageState> {
        self.map.remove(key).map(|entry| entry.state)
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (&String, &mut ImageState)> {
        self.map.iter_mut().map(|(k, entry)| (k, &mut entry.state))
    }

    pub(crate) fn loaded_bytes(&self) -> usize {
        self.map.values().map(|entry| entry.state.byte_size()).sum()
    }

    pub(crate) fn is_at_budget(&self) -> bool {
        self.loaded_bytes() >= self.max_bytes || self.map.len() >= self.max_entries
    }

    #[cfg(test)]
    pub(crate) fn insert(&mut self, key: String, state: ImageState) {
        let empty = HashSet::new();
        self.insert_protecting(key, state, &empty);
    }

    pub(crate) fn insert_protecting(
        &mut self,
        key: String,
        state: ImageState,
        protected: &HashSet<String>,
    ) {
        let tick = self.next_clock();
        self.map.insert(
            key.clone(),
            ImageCacheEntry {
                state,
                last_used: tick,
            },
        );
        self.evict_if_needed(protected, Some(&key));
    }

    pub(crate) fn evict_unprotected(&mut self, protected: &HashSet<String>) {
        self.evict_if_needed(protected, None);
    }

    fn evict_if_needed(&mut self, protected: &HashSet<String>, keep: Option<&str>) {
        let is_protected =
            |k: &String| keep.is_some_and(|kept| kept == k.as_str()) || protected.contains(k);

        let mut loaded_bytes = self.loaded_bytes();
        while loaded_bytes > self.max_bytes {
            let victim = self
                .map
                .iter()
                .filter(|(k, entry)| entry.state.byte_size() > 0 && !is_protected(k))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone());
            let Some(victim) = victim else {
                break;
            };
            if let Some(removed) = self.map.remove(&victim) {
                loaded_bytes = loaded_bytes.saturating_sub(removed.state.byte_size());
            }
        }

        while self.map.len() > self.max_entries {
            let victim = self
                .map
                .iter()
                .filter(|(k, _)| !is_protected(k))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone());
            let Some(victim) = victim else {
                break;
            };
            self.map.remove(&victim);
        }
    }

    #[cfg(test)]
    pub(crate) fn set_limits_for_test(&mut self, max_bytes: usize, max_entries: usize) {
        self.max_bytes = max_bytes;
        self.max_entries = max_entries;
    }
}

/// How many times a single image URL is fetched before giving up on it.
pub(crate) const MAX_IMAGE_FETCH_ATTEMPTS: u8 = 3;
/// Ticks to wait before retrying a failed fetch (~3s at the fast tick rate).
pub(crate) const IMAGE_RETRY_TICKS: usize = 40;

pub enum SnippetState {
    Loading,
    Loaded(Vec<String>),
    Failed,
}

#[derive(Debug, Clone)]
pub enum CiLogState {
    Loading,
    Loaded(Arc<String>),
    Failed(String),
}

#[cfg(test)]
mod active_operation_tests {
    use super::ActiveOperation;

    #[test]
    fn github_operations_have_action_specific_progress_labels() {
        assert_eq!(ActiveOperation::PostingComment.label(), "Posting comment");
        assert_eq!(
            ActiveOperation::SubmittingReview.label(),
            "Submitting review"
        );
        assert_eq!(ActiveOperation::MergingPullRequest.label(), "Merging PR");
        assert_eq!(
            ActiveOperation::EnablingAutoMerge.label(),
            "Enabling Auto Merge"
        );
        assert_eq!(ActiveOperation::ClosingPullRequest.label(), "Closing PR");
        assert_eq!(
            ActiveOperation::ChangingDraftStatus { make_draft: true }.label(),
            "Converting to draft"
        );
        assert_eq!(
            ActiveOperation::ChangingDraftStatus { make_draft: false }.label(),
            "Marking as ready"
        );
        assert_eq!(
            ActiveOperation::UpdatingThread { resolved: true }.label(),
            "Resolving thread"
        );
        assert_eq!(
            ActiveOperation::UpdatingThread { resolved: false }.label(),
            "Reopening thread"
        );
        assert_eq!(
            ActiveOperation::RequestingReview.label(),
            "Requesting review"
        );
        assert_eq!(ActiveOperation::RerunningCi.label(), "Rerunning CI");
        assert_eq!(ActiveOperation::AddingReaction.label(), "Adding reaction");
        assert_eq!(
            ActiveOperation::MinimizingComment.label(),
            "Minimizing comment"
        );
        assert_eq!(
            ActiveOperation::PreparingWorktree.label(),
            "Preparing worktree"
        );
        assert_eq!(
            ActiveOperation::LoadingWorktreeDiff.label(),
            "Loading local diff"
        );
        assert_eq!(
            ActiveOperation::RefreshingLocalChanges.label(),
            "Refreshing local changes"
        );
    }

    #[test]
    fn only_comment_operations_complete_with_diff_refresh() {
        assert!(ActiveOperation::PostingComment.completes_with_diff());
        assert!(ActiveOperation::SubmittingReview.completes_with_diff());
        assert!(!ActiveOperation::AddingReaction.completes_with_diff());
        assert!(!ActiveOperation::MergingPullRequest.completes_with_diff());
    }

    #[test]
    fn local_diff_loading_blocks_input_but_preparation_does_not() {
        assert!(!ActiveOperation::PostingComment.blocks_input());
        assert!(!ActiveOperation::MergingPullRequest.blocks_input());
        assert!(!ActiveOperation::PreparingWorktree.blocks_input());
        assert!(ActiveOperation::LoadingWorktreeDiff.blocks_input());
        assert!(!ActiveOperation::PreparingLaunchWorktree.blocks_input());
        assert!(!ActiveOperation::RefreshingLocalChanges.blocks_input());
    }
}
