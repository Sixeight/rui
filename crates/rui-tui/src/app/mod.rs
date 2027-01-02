use background_agent::AgentTerminal;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use ratatui_image::picker::Picker;
use ratatui_textarea::TextArea;

use anyhow::Result;
use syntect::highlighting::Theme;
use tokio::task::JoinHandle;

use crate::config::Config;
use crate::definition::DefinitionIndex;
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

mod cache_versions;
mod image_cache;
mod lru;
mod overlay_state;
mod pending_action;

use cache_versions::CacheVersions;
#[cfg(test)]
pub(crate) use image_cache::IMAGE_CACHE_MAX_BYTES;
pub(crate) use image_cache::{IMAGE_RETRY_TICKS, ImageCache, MAX_IMAGE_FETCH_ATTEMPTS};
pub use image_cache::{ImageState, LoadedImage};
pub(crate) use lru::LruCache;
use overlay_state::{
    CiPopupState, CodeNavState, CommentListState, HelpOverlayState, ImagePipelineState,
    MergePopupState, RexSyncState, SubmitPopupState, TaskLogOverlayState,
};
pub(crate) use pending_action::{ActiveOperation, DraftConfirmTarget, MergePopupMode};
use pending_action::{MergeRequest, PendingAction, PostCheckoutAction};

mod agent_context;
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
pub(crate) use run_agent::SendPromptState;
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
    lockfile_raw_mode: bool,
    wrap_width: usize,
    code_wrap_width: Option<usize>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct SideBySideTotalKey {
    annotation: AnnotatedDiffKey,
    panel_width: u16,
    wrap_lines: bool,
    ribbon_mode: crate::ui::review_view::SideRibbonMode,
    lockfile_raw_mode: bool,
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

    submit_state: SubmitPopupState,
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
    versions: CacheVersions,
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
    help: HelpOverlayState,
    task_log: TaskLogOverlayState,
    file_list_scroll: Cell<usize>,
    comment_preview: bool,
    mention_active: bool,
    mention_candidates: Vec<String>,
    mention_index: usize,
    comment_list: CommentListState,
    ci_popup: CiPopupState,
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
    last_review_sha: Option<String>,
    images: ImagePipelineState,
    snippet_cache: RefCell<LruCache<String, SnippetState>>,
    snippet_fetch_queue: RefCell<Vec<String>>,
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
    merge_state: MergePopupState,
    code_nav: CodeNavState,
    owner_filter_popup: bool,
    owner_filter_popup_index: usize,
    owner_filter_popup_pending: crate::types::PrOwnerFilter,
    ci_filter_popup: bool,
    ci_filter_popup_index: usize,
    ci_filter_popup_pending: CiFilter,
    show_whitespace: bool,
    diff_wrap_lines: bool,
    side_ribbon_mode: crate::ui::review_view::SideRibbonMode,
    lockfile_raw_mode: bool,
    adaptive_context: bool,
    /// Expanded adaptive-fold runs keyed by (file_index, annotated line start).
    adaptive_fold_expanded: HashSet<(usize, usize)>,
    density_mode: DensityMode,
    /// Expanded density-fold runs keyed by (file_index, annotated line start).
    density_fold_expanded: HashSet<(usize, usize)>,
    indent_fold_expanded: HashSet<(usize, usize)>,
    /// Cursor-indexed maps published by the active diff renderer (folds, hunks,
    /// comments, reactions, moved targets, diff lines, and cluster rows).
    cursor_maps: RefCell<DiffCursorMaps>,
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
    agent_prompt_send_state: Option<run_agent::SendPromptState>,
    agent_prompt_targets_refresh_requested: bool,
    pending_agent_prompt_send: Option<run_agent::PendingAgentPromptSend>,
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
    rex_sync: RexSyncState,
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
                .map(|c| c.effective_updated_at())
                .max()
                .unwrap_or(""),
            Self::PrComment(comment) => comment.effective_updated_at(),
        }
    }

    pub(super) fn creation_id(&self) -> u64 {
        match self {
            Self::Thread(thread) => thread.comments.first().map_or(0, |c| c.id),
            Self::PrComment(comment) => comment.id.or(comment.review_id).unwrap_or(0),
        }
    }

    pub(super) fn latest_id(&self) -> u64 {
        match self {
            Self::Thread(thread) => thread.comments.iter().map(|c| c.id).max().unwrap_or(0),
            Self::PrComment(comment) => comment.id.or(comment.review_id).unwrap_or(0),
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
