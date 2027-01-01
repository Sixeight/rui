use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use ratatui_image::picker::Picker;
use ratatui_textarea::TextArea;

use crate::definition::{DefinitionIndex, SymbolOutline};
use crate::types::{CommentSortKey, MergeFocus, MergeMethod, ReviewEvent, SortDir, SubmitFocus};

use super::image_cache::{IMAGE_CACHE_MAX_BYTES, IMAGE_CACHE_MAX_ENTRIES, ImageCache};
use super::lru::LruCache;
use super::pending_action::MergePopupMode;
use super::search_state::SearchState;
use super::{
    CiLogRequest, CiLogState, CommentListFilter, DefinitionCandidate, DefinitionIndexKey,
    DiscussionPaneFocus, ReferenceCandidate, UrlSelectorItem, run_tasks, state_view,
};

pub(super) struct HelpOverlayState {
    pub(super) open: bool,
    pub(super) query: String,
    pub(super) search_editing: bool,
    pub(super) scroll: Cell<usize>,
    pub(super) selected: usize,
    pub(super) follow_selection: Cell<bool>,
    pub(super) tab: usize,
    pub(super) viewport: Cell<usize>,
    pub(super) max_scroll: Cell<usize>,
}

impl Default for HelpOverlayState {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            search_editing: false,
            scroll: Cell::new(0),
            selected: 0,
            follow_selection: Cell::new(true),
            tab: 0,
            viewport: Cell::new(0),
            max_scroll: Cell::new(0),
        }
    }
}

impl HelpOverlayState {
    pub(super) fn reset(&mut self) {
        self.query.clear();
        self.search_editing = false;
        self.scroll.set(0);
        self.selected = 0;
        self.follow_selection.set(true);
        self.tab = 0;
    }
}

pub(super) struct TaskLogOverlayState {
    pub(super) open: bool,
    pub(super) follow: bool,
    pub(super) scroll: usize,
    pub(super) arm_top: bool,
    pub(super) viewport: Cell<usize>,
    pub(super) max_scroll: Cell<usize>,
}

impl Default for TaskLogOverlayState {
    fn default() -> Self {
        Self {
            open: false,
            follow: true,
            scroll: 0,
            arm_top: false,
            viewport: Cell::new(0),
            max_scroll: Cell::new(0),
        }
    }
}

pub(super) struct CommentListState {
    pub(super) open: bool,
    pub(super) index: usize,
    pub(super) scroll: usize,
    pub(super) filter: CommentListFilter,
    pub(super) sort_key: CommentSortKey,
    pub(super) sort_dir: SortDir,
    pub(super) detail_max_scroll: Cell<usize>,
    pub(super) detail_max_scroll_index: Cell<usize>,
    pub(super) list_h_scroll: usize,
    pub(super) list_scroll: Cell<usize>,
    pub(super) pane_focus: DiscussionPaneFocus,
}

impl CommentListState {
    pub(super) fn new(sort_key: CommentSortKey, sort_dir: SortDir) -> Self {
        Self {
            open: false,
            index: 0,
            scroll: 0,
            filter: CommentListFilter::All,
            sort_key,
            sort_dir,
            detail_max_scroll: Cell::new(0),
            detail_max_scroll_index: Cell::new(usize::MAX),
            list_h_scroll: 0,
            list_scroll: Cell::new(0),
            pane_focus: DiscussionPaneFocus::List,
        }
    }
}

pub(super) struct MergePopupState {
    pub(super) open: bool,
    pub(super) posts_comment: bool,
    pub(super) target: Option<run_tasks::PullRequestKey>,
    pub(super) mode: Option<MergePopupMode>,
    pub(super) body: TextArea<'static>,
    pub(super) method: MergeMethod,
    pub(super) focus: MergeFocus,
}

impl Default for MergePopupState {
    fn default() -> Self {
        Self {
            open: false,
            posts_comment: false,
            target: None,
            mode: None,
            body: TextArea::default(),
            method: MergeMethod::Squash,
            focus: MergeFocus::Body,
        }
    }
}

pub(super) struct SubmitPopupState {
    pub(super) open: bool,
    pub(super) body: TextArea<'static>,
    pub(super) event: ReviewEvent,
    pub(super) focus: SubmitFocus,
}

impl Default for SubmitPopupState {
    fn default() -> Self {
        Self {
            open: false,
            body: TextArea::default(),
            event: ReviewEvent::Comment,
            focus: SubmitFocus::Body,
        }
    }
}

pub(super) struct ImagePipelineState {
    pub(super) viewer_url: Option<String>,
    pub(super) picker: Option<Option<Picker>>,
    pub(super) cache: RefCell<ImageCache>,
    pub(super) fetch_queue: RefCell<Vec<state_view::ImageFetchRequest>>,
    /// URLs whose image was drawn in the frame currently being rendered.
    pub(super) rendered: RefCell<HashSet<String>>,
    /// URLs protected from cache eviction while visible or laid out in the active frame.
    pub(super) protected: RefCell<HashSet<String>>,
    /// URLs with a download in flight. Kept outside the LRU so that evicting a
    /// `Loading` entry cannot spawn the same download again on every redraw.
    pub(super) in_flight: RefCell<HashSet<String>>,
    /// Fetches spent per URL. Also outside the LRU: a conversation with more
    /// images than the cache holds would otherwise lose the count of a dead
    /// URL and go back to asking for it for the rest of the session.
    pub(super) fetch_attempts: RefCell<HashMap<String, u8>>,
}

impl Default for ImagePipelineState {
    fn default() -> Self {
        Self {
            viewer_url: None,
            picker: None,
            cache: RefCell::new(ImageCache::new(
                IMAGE_CACHE_MAX_BYTES,
                IMAGE_CACHE_MAX_ENTRIES,
            )),
            fetch_queue: RefCell::new(Vec::new()),
            rendered: RefCell::new(HashSet::new()),
            protected: RefCell::new(HashSet::new()),
            in_flight: RefCell::new(HashSet::new()),
            fetch_attempts: RefCell::new(HashMap::new()),
        }
    }
}

#[derive(Default)]
pub(super) struct RexSyncState {
    pub(super) status_sent:
        Option<BTreeMap<Option<String>, crate::rex_status::ProgramStatusReport>>,
    pub(super) status_epoch: u64,
    pub(super) resume_sent: Option<crate::rex_resume::ResumeTarget>,
    pub(super) resume_epoch: u64,
    pub(super) resume_last_time: u64,
}

#[derive(Default)]
pub(super) struct CodeNavState {
    pub(super) url_selector_open: bool,
    pub(super) url_selector_urls: Vec<UrlSelectorItem>,
    pub(super) url_selector_index: usize,
    pub(super) url_selector_search: String,
    pub(super) url_selector_searching: bool,
    pub(super) definition_selector_open: bool,
    pub(super) definition_selector_items: Vec<DefinitionCandidate>,
    pub(super) definition_selector_index: usize,
    /// Symbol → definition sites, built lazily from the diff on the first `gd`.
    /// Keyed by the inputs that renumber `diff_idx`.
    pub(super) definition_index: RefCell<Option<(DefinitionIndexKey, Arc<DefinitionIndex>)>>,
    pub(super) reference_selector_open: bool,
    pub(super) reference_selector_items: Vec<ReferenceCandidate>,
    pub(super) reference_selector_index: usize,
    pub(super) symbol_outline_open: bool,
    pub(super) symbol_outline_items: Vec<SymbolOutline>,
    pub(super) symbol_outline_index: usize,
    pub(super) symbol_outline_search: SearchState,
    pub(super) global_search_results: Vec<(usize, usize, String)>,
    pub(super) global_search_open: bool,
    pub(super) global_search_index: usize,
}

pub(super) struct CiPopupState {
    pub(super) open: bool,
    pub(super) index: usize,
    pub(super) search: SearchState,
    pub(super) annotation_scroll: usize,
    /// Cursor line within the CI detail pane (absolute index into rendered detail lines).
    pub(super) detail_cursor: Cell<usize>,
    /// After fold toggles, snap cursor to this group's header on next render.
    pub(super) detail_pending_focus_group: Cell<Option<u32>>,
    pub(super) detail_pending_scroll: Cell<Option<usize>>,
    pub(super) detail_end_offset: Cell<Option<usize>>,
    pub(super) detail_max_scroll: Cell<usize>,
    pub(super) detail_max_scroll_index: Cell<usize>,
    /// Fully rendered CI log body for the active fold/width (skip ANSI re-render on scroll).
    pub(super) log_render_cache: RefCell<Option<crate::ui::review_view::ci_log::CiLogRenderCache>>,
    pub(super) log_cache: RefCell<LruCache<String, CiLogState>>,
    pub(super) log_fetch_queue: RefCell<Vec<CiLogRequest>>,
    /// Per check `details_url`, how CI log groups are expanded.
    pub(super) log_fold: RefCell<HashMap<String, crate::ui::review_view::ci_log::CiLogFoldState>>,
    /// Parsed CI log trees keyed by `details_url` (avoids re-parsing every frame).
    pub(super) log_document_cache:
        RefCell<LruCache<String, Arc<crate::ui::review_view::ci_log::CiLogDocument>>>,
    /// Parallel to the last rendered CI detail lines (for fold toggles).
    pub(super) log_line_meta: Cell<Vec<crate::ui::review_view::ci_log::CiLogLineMeta>>,
    pub(super) log_smart_expanded: Cell<HashSet<u32>>,
    pub(super) log_all_group_ids: Cell<HashSet<u32>>,
    /// URLs whose freshly loaded logs should autoscroll to the first issue once.
    pub(super) log_autoscroll_pending: RefCell<HashSet<String>>,
}

impl Default for CiPopupState {
    fn default() -> Self {
        Self {
            open: false,
            index: 0,
            search: SearchState::default(),
            annotation_scroll: 0,
            detail_cursor: Cell::new(0),
            detail_pending_focus_group: Cell::new(None),
            detail_pending_scroll: Cell::new(None),
            detail_end_offset: Cell::new(None),
            detail_max_scroll: Cell::new(0),
            detail_max_scroll_index: Cell::new(usize::MAX),
            log_render_cache: RefCell::new(None),
            log_cache: RefCell::new(LruCache::new(8)),
            log_fetch_queue: RefCell::new(Vec::new()),
            log_fold: RefCell::new(HashMap::new()),
            log_document_cache: RefCell::new(LruCache::new(8)),
            log_line_meta: Cell::new(Vec::new()),
            log_smart_expanded: Cell::new(HashSet::new()),
            log_all_group_ids: Cell::new(HashSet::new()),
            log_autoscroll_pending: RefCell::new(HashSet::new()),
        }
    }
}
