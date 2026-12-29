use super::*;
use ratatui::Frame;

struct LoadedAppConfig {
    config: Config,
    config_warning: Option<String>,
    theme: Theme,
    diff_view_mode: DiffViewMode,
    draft_filter: DraftFilter,
    hide_muted: bool,
    pr_owner_filter: crate::types::PrOwnerFilter,
    ci_filter: CiFilter,
    diff_ignore_whitespace: bool,
    diff_filter: DiffFilter,
    hide_viewed: bool,
    hide_generated: bool,
    hide_resolved_comments: bool,
    comment_list_sort_key: CommentSortKey,
    comment_list_sort_dir: SortDir,
    density_mode: DensityMode,
    diff_wrap_lines: bool,
}

impl App {
    /// The analyzer is fixed for this App and every worker sharing its caches.
    pub fn new_with_source_analyzer(
        analyzer: Arc<dyn rui_core::source::SourceAnalyzer>,
    ) -> Result<Self> {
        Self::new_for_pr_target_with_source_analyzer(None, analyzer)
    }

    pub fn new_for_pr_target_with_source_analyzer(
        pr_target: Option<&str>,
        analyzer: Arc<dyn rui_core::source::SourceAnalyzer>,
    ) -> Result<Self> {
        let mut app = Self::new_for_pr_target(pr_target)?;
        app.pipeline_context =
            crate::pipeline::model::PipelineContext::with_source_analyzer(analyzer);
        Ok(app)
    }

    pub fn new_local_with_source_analyzer(
        analyzer: Arc<dyn rui_core::source::SourceAnalyzer>,
    ) -> Result<Self> {
        let mut app = Self::new_local()?;
        app.pipeline_context =
            crate::pipeline::model::PipelineContext::with_source_analyzer(analyzer);
        Ok(app)
    }

    pub fn new() -> Result<Self> {
        Self::new_for_pr_target(None)
    }

    pub fn new_for_pr_target(pr_target: Option<&str>) -> Result<Self> {
        let local_repo = Self::resolve_startup_local_repo(local::detect_local_repo()?, pr_target)?;
        let settings = Self::load_app_config();
        let mut app = Self::build_base_app(local_repo, settings);
        if let Some(target) = pr_target {
            app.set_startup_pr_target(target)?;
        }
        Ok(app)
    }

    pub fn new_local() -> Result<Self> {
        let local_repo = Self::detect_local_git_repo_or_error()?;
        let branch = local::current_branch(&local_repo.root)?;
        let base = local::default_base_branch(&local_repo.root)?;
        let local_file_watcher = match local::LocalFileWatcher::new(&local_repo.root) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "local_file_watcher_unavailable"
                );
                None
            }
        };
        let settings = Self::load_app_config();
        let dummy_pr = Self::build_local_dummy_pr(&local_repo, branch, base);
        let mut app = Self::build_base_app(local_repo, settings);
        app.screen = Screen::Review(0);
        app.pull_requests = vec![dummy_pr];
        app.pr_panel_view = PrPanelView::None;
        app.loading = false;
        app.diff_loading = true;
        app.ci_filter = CiFilter::all();
        app.draft_filter = DraftFilter::All;
        app.pr_owner_filter = crate::types::PrOwnerFilter::all();
        app.show_line_comments = false;
        app.muted_prs = HashSet::new();
        app.pr_groups = crate::types::PrGroups::default();
        app.hide_muted = false;
        app.local_worktrees = Vec::new();
        app.local_mode = true;
        app.local_file_watcher = local_file_watcher;
        Ok(app)
    }

    pub fn set_startup_pr_target(&mut self, input: &str) -> Result<()> {
        let Some((owner, repo, number)) =
            super::state::parse_pr_url_input(input, &self.local_repo.owner, &self.local_repo.repo)
        else {
            anyhow::bail!("Invalid PR URL or number: {input}");
        };

        self.screen = Screen::Review(0);
        self.diff_loading = true;
        self.comments_loaded = false;
        self.diff_files.clear();
        self.file_version += 1;
        self.diff_focus = DiffFocus::FileList;
        self.diff_filter = DiffFilter::All;
        self.language_filter = None;
        self.pr_panel_view = PrPanelView::Conversation;
        self.startup_pr_mode = true;
        self.startup_pr_target = Some((owner.clone(), repo.clone(), number));
        self.pending_action = Some(PendingAction::FetchPrByUrl(owner, repo, number));
        self.loading = true;
        Ok(())
    }

    pub(super) fn apply_theme_mode(&mut self, mode: crate::ui::theme::ThemeMode) {
        if crate::ui::theme::mode() == mode {
            return;
        }
        crate::ui::theme::set_mode(mode);
        self.theme = crate::markdown::syntax::resolve_theme_for_mode(
            self.config.ui.review.syntax_theme.as_deref(),
            mode,
        );
        self.render_cache.borrow_mut().clear();
        self.cached_file_highlights.borrow_mut().clear();
        self.session_user_colors.borrow_mut().clear();
        *self.session_user_colors_key.borrow_mut() = None;
        *self.ci_log_render_cache.borrow_mut() = None;
        *self.markdown_preview_lines_cache.borrow_mut() = None;
        if let Some(agent) = self.agent_terminal.borrow_mut().as_mut() {
            agent.reload_theme();
        }
    }

    fn resolve_startup_local_repo(
        detected: Option<LocalRepo>,
        pr_target: Option<&str>,
    ) -> Result<LocalRepo> {
        if let Some(repo) = detected {
            return Ok(repo);
        }
        if let Some(target) = pr_target
            && let Some((owner, repo, _)) = super::state::parse_pr_url_input(target, "", "")
        {
            return Ok(LocalRepo {
                root: PathBuf::new(),
                owner,
                repo,
            });
        }
        anyhow::bail!(
            "rui must be run inside a git repository with a GitHub remote, or given a PR URL (e.g. https://github.com/owner/repo/pull/123).\nTip: run 'rui --local' to review local git diffs without GitHub."
        )
    }

    fn detect_local_git_repo_or_error() -> Result<LocalRepo> {
        local::detect_local_git_repo()?
            .ok_or_else(|| anyhow::anyhow!("rui --local must be run inside a git repository"))
    }

    fn load_app_config() -> LoadedAppConfig {
        let (config, config_warning) = Config::load_with_warning();
        let initial_mode = crate::ui::theme::resolve_non_interactive_mode(config.ui.theme);
        crate::ui::theme::set_mode(initial_mode);
        crate::ui::icons::set_mode(crate::ui::icons::resolve_mode(config.ui.icons));
        let theme = crate::markdown::syntax::resolve_theme_for_mode(
            config.ui.review.syntax_theme.as_deref(),
            initial_mode,
        );
        let diff_view_mode = if config.ui.diff_mode == "side-by-side" {
            DiffViewMode::SideBySide
        } else {
            DiffViewMode::Unified
        };
        LoadedAppConfig {
            config_warning,
            theme,
            diff_view_mode,
            draft_filter: config.ui.list.draft,
            hide_muted: config.ui.list.hide_muted,
            pr_owner_filter: config.ui.list.owner.clone(),
            ci_filter: config.ui.list.ci.clone(),
            diff_ignore_whitespace: config.ui.review.ignore_whitespace,
            diff_filter: config.ui.review.files,
            hide_viewed: config.ui.review.hide_viewed,
            hide_generated: config.ui.review.hide_generated,
            hide_resolved_comments: config.ui.review.hide_resolved_comments,
            comment_list_sort_key: config.ui.review.comments_sort,
            comment_list_sort_dir: config.ui.review.comments_sort_dir,
            density_mode: config.ui.review.density,
            diff_wrap_lines: config.ui.review.wrap_lines,
            config,
        }
    }

    fn build_local_dummy_pr(local_repo: &LocalRepo, branch: String, base: String) -> PullRequest {
        PullRequest {
            owner: local_repo.owner.clone(),
            repo: local_repo.repo.clone(),
            number: 0,
            title: branch.clone(),
            body: String::new(),
            author: std::env::var("USER").unwrap_or_else(|_| "local".to_string()),
            is_author: true,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: String::new(),
            updated_at: String::new(),
            closed_at: None,
            checks_state: crate::types::ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state: crate::types::ReviewState::Mine,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: branch,
            head_oid: String::new(),
            base_ref_name: base,
            stacked_base_ref_name: String::new(),
            stack_number: None,
            stack_size: None,
            stack_position: None,
            additions: 0,
            deletions: 0,
            changed_files: 0,
            directly_requested: false,
            assignees: Vec::new(),
            conflicting: false,
            review_decision: None,
            merge_state_status: None,
            comment_count: 0,
            commit_count: 0,
            review_thread_count: 0,
            unresolved_review_thread_count: 0,
            unresolved_threads_hydrated: false,
            merge_queue_position: None,
            merge_queue_state: None,
            auto_merge_enabled: false,
            required_approving_review_count: 0,
            requires_code_owner_reviews: false,
            reactions: Default::default(),
        }
    }

    fn build_base_app(local_repo: LocalRepo, settings: LoadedAppConfig) -> Self {
        let LoadedAppConfig {
            config,
            config_warning,
            theme,
            diff_view_mode,
            draft_filter,
            hide_muted,
            pr_owner_filter,
            ci_filter,
            diff_ignore_whitespace,
            diff_filter,
            hide_viewed,
            hide_generated,
            hide_resolved_comments,
            comment_list_sort_key,
            comment_list_sort_dir,
            density_mode,
            diff_wrap_lines,
        } = settings;
        let local_worktrees = local::list_worktrees(&local_repo);
        let resume_cwd = std::env::current_dir()
            .ok()
            .filter(|path| path.is_absolute())
            .or_else(|| {
                local_repo
                    .root
                    .is_absolute()
                    .then(|| local_repo.root.clone())
            });
        let mut app = Self {
            pipeline_context: crate::pipeline::model::PipelineContext::default(),
            running: true,
            screen: Screen::List,
            pull_requests: Vec::new(),
            selected_index: 0,
            focused_pr_group: None,
            section_popup: None,
            fetch_remote_popup: None,
            selected_fetch_remote: None,
            pr_list_state: RefCell::new(ratatui::widgets::ListState::default()),
            loading: true,
            diff_files: Vec::new(),
            changed_files: HashSet::new(),
            local_file_fingerprints: HashMap::new(),
            diff_file_index: 0,
            diff_scroll: 0,
            diff_cursor: 0,
            diff_h_scroll: 0,
            moved_comparison: None,
            diff_loading: false,
            comments_loaded: false,
            error_message: None,
            error_scroll: 0,
            error_log: VecDeque::new(),
            error_log_open: false,
            pending_action: None,
            queued_github_mutations: VecDeque::new(),
            diff_cache: LruCache::new(6),
            diff_view_mode,
            diff_focus: DiffFocus::FileList,
            review_sidebar_open: true,
            diff_ignore_whitespace,
            diff_filter,
            diff_filter_popup: false,
            diff_filter_popup_index: 0,
            language_filter: None,
            language_filter_popup: false,
            language_filter_popup_index: 0,
            language_filter_popup_options: vec![None],
            diff_count_prefix: None,
            pending_prefix: None,
            pending_prefix_show_at: None,
            tick_count: 0,
            fold_preview_candidate: None,
            fold_preview_elapsed_ticks: 0,
            fold_preview_target: None,
            pr_node_id: None,
            hide_viewed,
            hide_generated,
            file_sort_key: FileSortKey::Deps,
            file_sort_dir: SortDir::Asc,
            file_list_view_mode: FileListViewMode::default(),
            search: SearchState::default(),
            suspended_list_search_query: None,
            diff_search: SearchState::default(),
            sort_key: SortKey::Updated,
            sort_dir: SortDir::Desc,
            ci_filter,
            draft_filter,
            draft_filter_popup: false,
            draft_filter_popup_index: 0,
            list_action_popup: false,
            list_action_popup_index: 0,
            list_action_search: String::new(),
            list_action_searching: false,
            label_editor: None,
            repo_labels_cache: HashMap::new(),
            pending_repo_labels_fetch: None,
            pr_owner_filter,
            attention_filter: AttentionFilter::All,
            attention_filter_popup: false,
            attention_filter_popup_index: 0,
            diff_comments: Arc::new(HashMap::new()),
            comment_id_index: HashMap::new(),
            pr_comments: Arc::new(Vec::new()),
            pr_panel_view: PrPanelView::None,
            description_source_visible: false,
            show_line_comments: true,
            hide_resolved_comments,
            comment_editing: false,
            comment: TextArea::default(),
            comment_target: CommentTarget::None,
            editing_pending_comment: None,
            review: rui_core::review::ReviewSession::default(),
            agent_draft_ids: HashSet::new(),
            launch_editor: false,
            launch_agent: false,
            attach_background_agent: None,
            detach_background_agent: None,
            agent_terminal: RefCell::new(None),
            agent_terminal_notify: Arc::new(tokio::sync::Notify::new()),
            background_agent_window_requested: false,
            available_background_agents: HashSet::new(),
            background_agent_states: HashMap::new(),
            window_attached_background_agents: HashSet::new(),
            repo_status: rui_core::repo_status::status_path(&local_repo.owner, &local_repo.repo)
                .map(rui_core::repo_status::RepoStatusWriter::new),
            control_socket: None,
            merged_background_agents: HashSet::new(),
            launch_editor_in_worktree: false,
            launch_shell_in_worktree: false,
            active_operation: None,
            local_checkout_operation: None,
            comment_post_flash_pending: false,
            operation_progress: std::sync::Arc::new(std::sync::Mutex::new(String::new())),
            post_checkout_action: None,
            launch_checkout_pr: None,
            local_checkout_pr: None,

            submit_popup: false,
            submit: TextArea::default(),
            submit_event: ReviewEvent::Comment,
            submit_focus: SubmitFocus::Body,
            flash_message: None,
            pending_terminal_alerts: Vec::new(),
            agent_messages: Vec::new(),
            agent_messages_open: false,
            agent_messages_scroll: 0,
            diff_position_cache: HashMap::new(),
            comment_etag: None,
            code_owner_status: None,
            last_etag_check: 0,
            ci_summary_refresh: false,
            last_pr_list_refresh: 0,
            pr_list_refresh_after: 0,
            pr_list_fetched_at: 0,
            pr_list_scope: crate::types::PrListScope::Involved,
            show_pr_history: false,
            stashed_open_pr_list: None,
            stashed_history_pr_list: None,
            pr_status_generation: 0,
            pr_mutation_revision: 0,
            local_pr_mutations: Vec::new(),
            pr_list_refresh_pending: false,
            pr_list_full_refresh_requested: false,
            bg_refreshing: false,
            collapsed_dirs: HashSet::new(),
            focused_dir: None,
            comment_selection_anchor: None,
            pr_panel_total_lines: Cell::new(0),
            conversation_row_texts: RefCell::new(Vec::new()),
            ci_line_to_run: RefCell::new(Vec::new()),
            conv_quote_map: RefCell::new(Vec::new()),
            conv_reply_map: RefCell::new(Vec::new()),
            conv_media_map: RefCell::new(Vec::new()),
            conv_image_positions: RefCell::new(Vec::new()),
            conv_image_index: 0,
            conv_reaction_map: RefCell::new(Vec::new()),
            conv_jump_map: RefCell::new(Vec::new()),
            change_map_expanded: Cell::new(false),
            reaction_selector_open: false,
            reaction_selector_index: 0,
            reaction_selector_target: None,
            ci_success_collapsed: true,
            ci_success_summary_line: Cell::new(usize::MAX),
            pr_version: 0,
            file_version: 0,
            collapsed_version: 0,
            comments_version: 0,
            ci_version: 0,
            cached_visible_prs: RefCell::new(None),
            cached_visible_files: RefCell::new(None),
            cached_file_list_layout: RefCell::new(None),
            file_list_preparing: Cell::new(false),
            cached_import_edges: RefCell::new(None),
            import_graph_skipped: Cell::new(false),
            cached_annotated_diff: RefCell::new(LruCache::new(8)),
            cached_unified_total: RefCell::new(LruCache::new(8)),
            cached_file_list_counts: RefCell::new(LruCache::new(4)),
            cached_has_whitespace_hunks: RefCell::new(None),
            cached_file_signal: RefCell::new(LruCache::new(4)),
            cached_pr_substitutions: RefCell::new(None),
            cached_review_overview: RefCell::new(None),
            cached_control_context: RefCell::new(None),
            cached_breadcrumbs: RefCell::new(LruCache::new(16)),
            cached_sbs_total: RefCell::new(LruCache::new(8)),
            cached_markdown_block_lines: RefCell::new(LruCache::new(256)),
            cached_markdown_block_last_lines: RefCell::new(LruCache::new(256)),
            cached_diff_items: RefCell::new(None),
            session_user_colors: RefCell::new(HashMap::new()),
            session_user_colors_key: RefCell::new(None),
            cached_terminal_size: Cell::new(None),
            screen_links: RefCell::new(screen_links::ScreenLinkMap::default()),
            #[cfg(test)]
            last_opened_url: RefCell::new(None),
            pr_commits: Vec::new(),
            timeline: Vec::new(),
            commit_range: CommitRange::All,
            commit_selector_open: false,
            commit_selector_index: 0,
            line_commit_popup_open: false,
            line_commit: None,
            line_commit_loading: false,
            line_commit_query: None,
            commit_diff_files: None,
            moved_code: MovedCodeMap::empty(),
            commit_moved_code: None,
            generated_patterns: Vec::new(),
            documentation_patterns: Vec::new(),
            base_sha: None,
            help_open: false,
            help_query: String::new(),
            help_search_editing: false,
            help_scroll: Cell::new(0),
            help_selected: 0,
            help_follow_selection: Cell::new(true),
            help_tab: 0,
            help_viewport: Cell::new(0),
            help_max_scroll: Cell::new(0),
            task_log_open: false,
            task_log_follow: true,
            task_log_scroll: 0,
            task_log_arm_top: false,
            task_log_viewport: Cell::new(0),
            task_log_max_scroll: Cell::new(0),
            file_list_scroll: Cell::new(0),
            comment_preview: false,
            mention_active: false,
            mention_candidates: Vec::new(),
            mention_index: 0,
            comment_list_open: false,
            comment_list_index: 0,
            comment_list_scroll: 0,
            comment_list_filter: CommentListFilter::All,
            comment_list_sort_key,
            comment_list_sort_dir,
            comment_detail_max_scroll: Cell::new(0),
            comment_detail_max_scroll_index: Cell::new(usize::MAX),
            discussion_list_h_scroll: 0,
            discussion_list_scroll: Cell::new(0),
            discussion_pane_focus: DiscussionPaneFocus::List,
            ci_popup_open: false,
            ci_popup_index: 0,
            ci_search: SearchState::default(),
            ci_annotation_scroll: 0,
            ci_detail_cursor: Cell::new(0),
            ci_detail_pending_focus_group: Cell::new(None),
            ci_detail_pending_scroll: Cell::new(None),
            ci_detail_end_offset: Cell::new(None),
            ci_detail_max_scroll: Cell::new(0),
            ci_detail_max_scroll_index: Cell::new(usize::MAX),
            popup_list_scroll: Cell::new(0),
            popup_list_rows: Cell::new(0),
            markdown_preview_open: false,
            markdown_details_toggled: HashSet::new(),
            markdown_details_rows: RefCell::new(HashMap::new()),
            markdown_details_popup_rows: RefCell::new(HashMap::new()),
            markdown_details_popup_lines: Cell::new(0),
            markdown_preview_path: String::new(),
            markdown_preview_content: String::new(),
            markdown_preview_source: super::markdown_preview::MarkdownPreviewSource::Diff,
            markdown_preview_lines_cache: RefCell::new(None),
            ci_log_render_cache: RefCell::new(None),
            global_search_results: Vec::new(),
            global_search_open: false,
            global_search_index: 0,
            last_review_sha: None,
            image_viewer_url: None,
            image_picker: None,
            image_cache: RefCell::new(ImageCache::new(
                IMAGE_CACHE_MAX_BYTES,
                IMAGE_CACHE_MAX_ENTRIES,
            )),
            image_fetch_queue: RefCell::new(Vec::new()),
            images_rendered: RefCell::new(std::collections::HashSet::new()),
            images_protected: RefCell::new(std::collections::HashSet::new()),
            images_in_flight: RefCell::new(std::collections::HashSet::new()),
            image_fetch_attempts: RefCell::new(HashMap::new()),
            snippet_cache: RefCell::new(LruCache::new(32)),
            snippet_fetch_queue: RefCell::new(Vec::new()),
            ci_log_cache: RefCell::new(LruCache::new(8)),
            ci_log_fetch_queue: RefCell::new(Vec::new()),
            ci_log_fold: RefCell::new(HashMap::new()),
            ci_log_document_cache: RefCell::new(LruCache::new(8)),
            ci_log_line_meta: Cell::new(Vec::new()),
            ci_log_smart_expanded: Cell::new(HashSet::new()),
            ci_log_all_group_ids: Cell::new(HashSet::new()),
            ci_log_autoscroll_pending: RefCell::new(HashSet::new()),
            raw_diff_cache: None,
            raw_diff_loading: false,
            muted_prs: github::client::load_muted_prs(&local_repo.owner, &local_repo.repo),
            pr_groups: github::client::load_pr_groups(&local_repo.owner, &local_repo.repo),
            cached_review_file_categories: RefCell::new(None),
            hide_muted,
            local_worktrees,
            local_repo,
            worktree_path: None,
            editor_file_path: None,
            render_cache: RefCell::new(RenderCache::new()),
            jump_list: Vec::new(),
            jump_list_pos: 0,
            session_store: SessionStore::load(),
            inbox_store: InboxStore::load(),
            config,
            ci_annotation_map: CiAnnotationMap::new(),
            description_summary: None,
            expanded_ranges: std::collections::HashMap::new(),
            review_summary_open: false,
            review_summary_selected: 0,
            review_summary_scroll: Cell::new(0),
            draft_confirm: false,
            draft_confirm_target: None,
            close_confirm: false,
            close_confirm_target: None,
            background_agent_stop_target: None,
            leave_review_confirm: None,
            rerequest_confirm: false,
            merge_popup: false,
            merge_popup_posts_comment: false,
            merge_popup_target: None,
            merge_popup_mode: None,
            merge: TextArea::default(),
            merge_method: MergeMethod::Squash,
            merge_focus: MergeFocus::Body,
            url_selector_open: false,
            url_selector_urls: Vec::new(),
            url_selector_index: 0,
            url_selector_search: String::new(),
            url_selector_searching: false,
            definition_selector_open: false,
            definition_selector_items: Vec::new(),
            definition_selector_index: 0,
            definition_index: RefCell::new(None),
            reference_selector_open: false,
            reference_selector_items: Vec::new(),
            reference_selector_index: 0,
            symbol_outline_open: false,
            symbol_outline_items: Vec::new(),
            symbol_outline_index: 0,
            symbol_outline_search: SearchState::default(),
            owner_filter_popup: false,
            owner_filter_popup_index: 0,
            owner_filter_popup_pending: crate::types::PrOwnerFilter::all(),
            ci_filter_popup: false,
            ci_filter_popup_index: 0,
            ci_filter_popup_pending: CiFilter::all(),
            show_whitespace: false,
            diff_wrap_lines,
            adaptive_context: true,
            adaptive_fold_expanded: HashSet::new(),
            adaptive_fold_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            density_mode,
            density_fold_expanded: HashSet::new(),
            density_fold_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            indent_fold_expanded: HashSet::new(),
            indent_fold_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            fold_preview_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            fold_anchor_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            hunk_header_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            context_expand_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            expanded_context_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            cursor_comment_targets: RefCell::new(Arc::new(Vec::new())),
            cursor_left_comment_targets: RefCell::new(Arc::new(Vec::new())),
            cursor_reaction_targets: RefCell::new(Arc::new(Vec::new())),
            cursor_moved_targets: RefCell::new(Arc::new(Vec::new())),
            diff_line_cursor_map: RefCell::new(Arc::new(HashMap::new())),
            cluster_cursor_rows: RefCell::new(Arc::new(Vec::new())),
            cluster_rows_generation: Cell::new(0),
            pending_moved_jump: None,
            pending_fold_anchor: None,
            pending_diff_jump: None,
            pending_cluster_jump: None,
            url_input_popup: false,
            url_input: TextArea::default(),
            agent_instruction_popup: false,
            agent_instruction: TextArea::default(),
            agent_instruction_launch_target: None,
            worktree_agent_launch_target: None,
            repo_agent_one_shot_prompt: false,
            one_shot_repo_agent_pending: None,
            one_shot_repo_agent_running: false,
            agent_list: agent_list::AgentList::default(),
            local_mode: false,
            local_diff_mode: local::LocalDiffMode::MainBranch,
            local_file_watcher: None,
            shutdown_notify: Arc::new(tokio::sync::Notify::new()),
            terminated_by_signal: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            local_reload_requested: false,
            startup_pr_mode: false,
            startup_pr_target: None,
            resume_cwd,
            marked_prs: HashSet::new(),
            bg_annotation_queue: Vec::new(),
            annotation_computing: RefCell::new(HashSet::new()),
            cached_file_highlights: RefCell::new(LruCache::new(8)),
            list_h_scroll: 0,
            list_h_scroll_max: Cell::new(usize::MAX),
            theme,
            rex_status_sent: None,
            rex_status_epoch: 0,
            rex_resume_sent: None,
            rex_resume_epoch: 0,
            rex_resume_last_time: 0,
        };
        if let Some(warning) = config_warning {
            app.set_error_flash_message(warning);
        }
        app
    }

    #[cfg(test)]
    pub(crate) fn new_test(local_repo: LocalRepo) -> Self {
        let mut app = Self::build_base_app(
            local_repo,
            LoadedAppConfig {
                config: Config::default(),
                config_warning: None,
                theme: resolve_theme(None),
                diff_view_mode: DiffViewMode::Unified,
                draft_filter: DraftFilter::All,
                hide_muted: false,
                pr_owner_filter: crate::types::PrOwnerFilter::all(),
                ci_filter: CiFilter::all(),
                diff_ignore_whitespace: false,
                diff_filter: DiffFilter::All,
                hide_viewed: true,
                hide_generated: false,
                hide_resolved_comments: true,
                comment_list_sort_key: CommentSortKey::Created,
                comment_list_sort_dir: SortDir::Asc,
                density_mode: DensityMode::Signal,
                diff_wrap_lines: false,
            },
        );
        app.resume_cwd = app
            .local_repo
            .root
            .is_absolute()
            .then(|| app.local_repo.root.clone());
        app.pipeline_context = crate::pipeline::model::PipelineContext::with_source_analyzer(
            Arc::new(rui_tree_sitter::LanguageRegistry::with_builtins()),
        );
        app.inbox_store = crate::inbox::InboxStore::default();
        app.session_store = crate::session::SessionStore::default();
        app.repo_status = None;
        app.muted_prs = HashSet::new();
        app.pr_groups = crate::types::PrGroups::default();
        app
    }

    pub fn ci_annotation_map(&self) -> &CiAnnotationMap {
        &self.ci_annotation_map
    }

    pub fn expanded_ranges(
        &self,
    ) -> &std::collections::HashMap<(usize, ContextExpandTarget), Vec<String>> {
        &self.expanded_ranges
    }

    pub fn review_summary_open(&self) -> bool {
        self.review_summary_open
    }

    pub fn review_summary_selected(&self) -> usize {
        self.review_summary_selected
    }

    pub(crate) fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        self.cached_terminal_size
            .set(Some((area.width, area.height)));
        self.screen_links.borrow_mut().begin_frame();
        crate::markdown::begin_frame_links();
        self.begin_image_frame();
        if self.agent_terminal_covers_frame(area.width) {
            self.release_offscreen_image_protocols();
            self.draw_agent_terminal(frame);
            self.draw_agent_switcher(frame);
            crate::ui::draw_flash_message(frame, self);
            let md_links = crate::markdown::take_frame_links();
            self.screen_links
                .borrow_mut()
                .capture_buffer(frame.buffer_mut(), md_links);
            return;
        }
        if self.agent_list.open {
            self.draw_agent_list(frame);
            if self.active_overlay() == Some(OverlayState::AgentInstruction) {
                crate::ui::draw_agent_instruction_popup(frame, self);
            }
            if self.background_agent_stop_confirm().is_some() {
                crate::ui::review_view::draw_background_agent_stop_confirm(frame, self);
            }
            if self.help_open {
                crate::ui::draw_help(frame, self);
            }
            if self.leave_review_confirm == Some(LeaveReview::App) {
                crate::ui::review_view::draw_leave_review_confirm(frame, self);
            }
            crate::ui::fetch_remote::draw(frame, self);
        } else {
            match self.screen {
                Screen::List => crate::ui::list::draw(frame, self),
                Screen::Review(_) => crate::ui::review_view::draw(frame, self),
            }
        }
        if self.image_viewer_url.is_some() {
            self.release_offscreen_image_protocols();
            self.draw_agent_terminal(frame);
            self.draw_agent_switcher(frame);
            crate::ui::draw_flash_message(frame, self);
            let md_links = crate::markdown::take_frame_links();
            self.screen_links
                .borrow_mut()
                .capture_buffer(frame.buffer_mut(), md_links);
            return;
        }
        crate::ui::which_key::draw(frame, self);
        let blocking_operation = self.blocking_operation();
        if blocking_operation.is_some() && !self.task_log_open {
            let progress = self.operation_progress();
            crate::ui::draw_blocking_loading(
                frame,
                self.content_area(frame.area()),
                blocking_operation,
                &progress,
                self.spinner_frame(),
            );
        }
        if self.error_message.is_some() && !self.task_log_open {
            crate::ui::draw_error_popup(frame, self);
        }
        if self.task_log_open {
            crate::ui::task_log::draw(frame, self);
        } else {
            crate::ui::agent_messages::draw(frame, self);
        }
        // Whatever this frame did not draw is gone from the terminal's image
        // store; drop its protocol so the next frame retransmits.
        self.release_offscreen_image_protocols();
        self.draw_agent_terminal(frame);
        self.draw_agent_switcher(frame);
        crate::ui::draw_flash_message(frame, self);
        let md_links = crate::markdown::take_frame_links();
        self.screen_links
            .borrow_mut()
            .capture_buffer(frame.buffer_mut(), md_links);
    }

    /// Identify the session by the PR on screen, not by the repository the
    /// process was started in — a PR opened by URL belongs to another repo and
    /// must not share a key with the local repo's PR of the same number.
    pub(super) fn session_key(&self) -> Option<String> {
        let (owner, repo, number) = self.current_pr_key()?;
        Some(format!("{owner}/{repo}#{number}"))
    }

    pub(super) fn save_session(&mut self) {
        if !matches!(self.screen, Screen::Review(_)) {
            return;
        }
        let Some(key) = self.session_key() else {
            return;
        };
        let viewed_files = self
            .diff_files
            .iter()
            .filter(|f| f.viewed)
            .map(|f| f.path.clone())
            .collect();
        let session = crate::session::PrSession {
            viewed_files,
            file_index: self.diff_file_index,
            scroll: self.diff_scroll,
            cursor: self.diff_cursor,
            head_sha: self.review.head_sha.clone(),
        };
        self.session_store.upsert(key, session);
        self.session_store.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_local_repo() -> LocalRepo {
        LocalRepo {
            root: PathBuf::from("/tmp/rui-test"),
            owner: "Sixeight".to_string(),
            repo: "rui".to_string(),
        }
    }

    /// Opening another repository's PR by URL must not read or overwrite the
    /// session of the local repository's PR with the same number.
    #[test]
    fn session_key_follows_the_pr_on_screen_not_the_local_repo() {
        let mut app = App::new_test(test_local_repo());
        app.pull_requests = vec![PullRequest::for_test("other-org", "other-repo", 42)];
        app.screen = Screen::Review(0);

        assert_eq!(
            app.session_key().as_deref(),
            Some("other-org/other-repo#42")
        );
    }

    #[test]
    fn session_key_is_absent_outside_the_review_screen() {
        let app = App::new_test(test_local_repo());

        assert_eq!(app.session_key(), None);
    }

    #[test]
    fn draw_startup_splash_leaves_the_footer_free_of_the_corner_loading_label() {
        use ratatui::{Terminal, backend::TestBackend};

        let app = App::new_test(test_local_repo());
        assert!(app.shows_startup_splash());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let buffer = terminal.backend().buffer();
        let rendered = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        let last_row = (0..80)
            .map(|x| buffer.cell((x, 23)).unwrap().symbol())
            .collect::<String>();
        assert!(rendered.contains("fetching pull requests"));
        assert!(rendered.contains("Sixeight/rui"));
        assert!(!last_row.contains("Loading review requests"));
        assert!(last_row.contains("help"));
    }

    #[test]
    fn preparing_file_list_draws_status_before_computing_visible_files() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 7)];
        app.screen = Screen::Review(0);
        app.set_diff_files_for_test(vec![DiffFile::from_status("src/main.rs", "modified")]);
        app.file_list_preparing.set(true);
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Preparing file list..."));
        assert!(app.cached_visible_files.borrow().is_none());

        app.file_list_preparing.set(false);
        terminal.draw(|frame| app.draw(frame)).unwrap();
        assert!(app.cached_visible_files.borrow().is_some());
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("main.rs"), "{rendered}");
    }

    #[test]
    fn draw_review_never_emits_terminal_control_chars_from_diff_text() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 7)];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::None;
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/\x1b]0;pwned\x07main.rs",
            "@@ -1 +1 @@ fn \x1b[2J\n-old\n+let s = \"\x1b]52;c;SGVsbG8=\x07\";",
            "modified",
        )]);
        app.diff_focus = DiffFocus::DiffContent;
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let content = terminal.backend().buffer().content();
        let rendered = content.iter().map(|cell| cell.symbol()).collect::<String>();
        assert!(rendered.contains("SGVsbG8="), "{rendered}");
        assert!(
            content
                .iter()
                .all(|cell| !cell.symbol().contains(['\x1b', '\x07'])),
            "{rendered:?}"
        );
    }

    fn side_by_side_review_rows(width: u16) -> Vec<String> {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 7)];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::None;
        app.diff_view_mode = DiffViewMode::SideBySide;
        app.diff_focus = DiffFocus::DiffContent;
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/main.rs",
            "@@ -1,2 +1,2 @@\n context\n-old value\n+new value",
            "modified",
        )]);
        let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        (0..20)
            .map(|y| {
                (0..width)
                    .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn side_by_side_mode_renders_unified_on_a_phone_width_terminal() {
        let rows = side_by_side_review_rows(46);

        assert!(rows.iter().any(|row| row.contains("old value")), "{rows:?}");
        assert!(rows.iter().any(|row| row.contains("new value")), "{rows:?}");
        assert!(
            !rows
                .iter()
                .any(|row| row.contains("old value") && row.contains("new value")),
            "{rows:?}"
        );
    }

    #[test]
    fn side_by_side_mode_stays_side_by_side_on_a_wide_terminal() {
        let rows = side_by_side_review_rows(160);

        assert!(
            rows.iter()
                .any(|row| row.contains("old value") && row.contains("new value")),
            "{rows:?}"
        );
    }

    #[test]
    fn waiting_for_diff_shows_loading_message_in_file_list() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 7)];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::None;
        app.diff_loading = true;
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Loading files..."));
    }

    #[test]
    fn waiting_for_diff_shows_loading_message_with_conversation_open() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 7)];
        app.screen = Screen::Review(0);
        app.pr_panel_view = PrPanelView::Conversation;
        app.diff_loading = true;
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Loading files..."));
    }

    #[test]
    fn draw_keeps_the_pr_list_when_rows_are_already_loaded() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        let mut pr = PullRequest::for_test("Sixeight", "rui", 7);
        pr.title = "Keep the list".to_string();
        app.pull_requests = vec![pr];
        app.loading = true;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Keep the list"));
        assert!(!rendered.contains("fetching pull requests"));
    }

    #[test]
    fn draw_keeps_the_subject_visible_on_a_phone_width_list() {
        use crate::types::ChecksState;
        use ratatui::{Terminal, backend::TestBackend};
        use unicode_width::UnicodeWidthStr;

        let pr = |number: u64, title: &str| {
            let mut pr = PullRequest::for_test("acme", "app", number);
            pr.title = title.to_string();
            pr.author = "sixeight".to_string();
            pr.is_author = true;
            pr.checks_state = ChecksState::Success;
            pr.head_ref_name = format!("branch-{number}");
            pr.updated_at = "2026-11-01T00:00:00Z".to_string();
            pr.assignees = vec!["alice".to_string(), "bob".to_string()];
            pr.additions = 128;
            pr.deletions = 42;
            pr.comment_count = 3;
            pr
        };
        let mut parent = pr(10101, "ci(github): ワークフロー設定をリポジトリ間で揃える");
        parent.stack_number = Some(1);
        parent.stack_position = Some(1);
        let mut child = pr(
            10102,
            "ci(github): ロックファイル検証を CI に足して漏れを防ぐ",
        );
        child.stack_number = Some(1);
        child.stack_position = Some(2);
        let mut scoped = pr(
            10201,
            "fix(http-client): タイムアウトを設定する処理を追加して再試行する",
        );
        scoped.checks_state = ChecksState::Pending;
        let unscoped = pr(10301, "chore: lint ルールを有効にする");
        let plain = pr(10302, "環境変数の戻し忘れを直す");
        let mut conflicting = pr(10303, "feat(catalog-api): キャッシュ再取得の待ちを短縮する");
        conflicting.conflicting = true;
        conflicting.draft = true;

        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.pull_requests = vec![scoped, parent, child, unscoped, plain, conflicting];
        let mut terminal = Terminal::new(TestBackend::new(55, 20)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..20)
            .map(|y| {
                let mut row = String::new();
                let mut x = 0;
                while x < 55 {
                    let symbol = buffer.cell((x, y)).unwrap().symbol();
                    row.push_str(symbol);
                    x += symbol.width().max(1) as u16;
                }
                row
            })
            .collect();
        let screen = rows.join("\n");
        for subject in [
            "github ロックファイル検証",
            "lint ルールを有効にする",
            "環境変数の戻し忘れを直す",
            "catalog-api キャッシュ再取得の待ち",
        ] {
            assert!(
                screen.contains(subject),
                "{subject} is off screen:\n{screen}"
            );
        }
    }

    #[test]
    fn draw_places_nonblocking_status_on_the_last_row() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.bg_refreshing = true;
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let buffer = terminal.backend().buffer();
        let last_row = (0..80)
            .map(|x| buffer.cell((x, 11)).unwrap().symbol())
            .collect::<String>();
        assert!(last_row.contains("Refreshing"));
    }

    #[test]
    fn draw_places_content_loading_status_on_the_last_row() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.image_cache.borrow_mut().insert(
            "https://example.com/image.png".to_string(),
            ImageState::Loading { attempts: 0 },
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let buffer = terminal.backend().buffer();
        let last_row = (0..80)
            .map(|x| buffer.cell((x, 11)).unwrap().symbol())
            .collect::<String>();
        assert!(last_row.contains("Loading content"));
    }

    #[test]
    fn task_log_screen_shows_running_work_and_history() {
        use ratatui::{Terminal, backend::TestBackend};

        crate::task_log::with_test_log(|| {
            let mut app = App::new_test(test_local_repo());
            app.loading = false;
            app.task_log_open = true;
            app.start_operation(ActiveOperation::PreparingWorktree);
            *app.operation_progress.lock().unwrap() = "Reading repository...".to_string();
            crate::task_log::global().push_note(
                crate::task_log::TaskLogKind::Error,
                "gh api failed: timeout",
            );
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

            terminal.draw(|frame| app.draw(frame)).unwrap();

            let rendered = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(rendered.contains("Logs"));
            assert!(rendered.contains("Preparing worktree"));
            assert!(rendered.contains("Reading repository..."));
            assert!(rendered.contains("gh api failed: timeout"));
            assert!(!rendered.contains("Please Wait"));
        });
    }

    #[test]
    fn agent_messages_popup_shows_what_the_agent_said() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.record_agent_message("Look at #4".into());
        app.open_agent_messages();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Agent messages"));
        assert!(rendered.contains("Look at #4"));
    }

    #[test]
    fn draw_places_blocking_loading_view_over_screen() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.start_operation(ActiveOperation::PreparingWorktree);
        *app.operation_progress.lock().unwrap() = "Reading repository...".to_string();
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

        terminal.draw(|frame| app.draw(frame)).unwrap();

        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(rendered.contains("Preparing worktree"));
        assert!(!rendered.contains("Input disabled"));
    }

    #[test]
    fn set_startup_pr_target_sets_fetch_action_for_full_url() {
        let local_repo = test_local_repo();
        let mut app = App::new_test(local_repo);

        app.set_startup_pr_target("https://github.com/octo/demo/pull/42")
            .unwrap();

        assert!(app.loading);
        assert!(matches!(app.screen, Screen::Review(0)));
        assert!(app.diff_loading);
        assert!(app.startup_pr_mode);
        assert_eq!(app.pr_panel_view, PrPanelView::Conversation);
        assert!(matches!(
            app.pending_action.as_ref(),
            Some(PendingAction::FetchPrByUrl(owner, repo, 42))
                if owner == "octo" && repo == "demo"
        ));
    }

    #[test]
    fn set_startup_pr_target_uses_local_repo_for_shorthand() {
        let local_repo = test_local_repo();
        let mut app = App::new_test(local_repo);

        app.set_startup_pr_target("#7").unwrap();

        assert!(matches!(
            app.pending_action.as_ref(),
            Some(PendingAction::FetchPrByUrl(owner, repo, 7))
                if owner == "Sixeight" && repo == "rui"
        ));
    }

    #[test]
    fn set_startup_pr_target_rejects_invalid_input() {
        let local_repo = test_local_repo();
        let mut app = App::new_test(local_repo);

        let err = app.set_startup_pr_target("not a pr").unwrap_err();

        assert!(err.to_string().contains("Invalid PR URL or number"));
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn resolve_startup_local_repo_accepts_full_pr_url_outside_git_repo() {
        let from_url =
            App::resolve_startup_local_repo(None, Some("https://github.com/octo/demo/pull/42"))
                .unwrap();
        assert_eq!(from_url.root, PathBuf::new());
        assert_eq!(from_url.owner, "octo");
        assert_eq!(from_url.repo, "demo");

        let from_shorthand_repo =
            App::resolve_startup_local_repo(None, Some("octo/demo#42")).unwrap();
        assert_eq!(from_shorthand_repo.root, PathBuf::new());
        assert_eq!(from_shorthand_repo.owner, "octo");
        assert_eq!(from_shorthand_repo.repo, "demo");

        assert!(App::resolve_startup_local_repo(None, None).is_err());
        assert!(App::resolve_startup_local_repo(None, Some("#42")).is_err());

        let detected = test_local_repo();
        let kept = App::resolve_startup_local_repo(
            Some(detected.clone()),
            Some("https://github.com/octo/demo/pull/42"),
        )
        .unwrap();
        assert_eq!(kept.root, detected.root);
        assert_eq!(kept.owner, detected.owner);
        assert_eq!(kept.repo, detected.repo);
    }

    #[test]
    fn draw_renders_draft_confirm_on_review_screen() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.diff_loading = false;
        let mut pr = PullRequest::for_test("Sixeight", "rui", 1);
        pr.is_author = true;
        app.pull_requests = vec![pr];
        app.screen = Screen::Review(0);
        app.draft_confirm = true;

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            rendered.contains("Convert to draft") || rendered.contains("draft"),
            "expected draft confirmation popup on review screen, got:\n{rendered}"
        );
    }

    #[test]
    fn draw_renders_agent_list_from_review_screen_and_fetch_remote_over_agent_list() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.diff_loading = false;
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 1)];
        app.screen = Screen::Review(0);
        app.agent_list.open = true;

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            rendered.contains("Agents"),
            "expected agent list to render over review screen, got:\n{rendered}"
        );

        app.fetch_remote_popup = Some(super::fetch_remote::FetchRemotePopup::new(
            vec!["origin".to_string(), "upstream".to_string()],
            super::fetch_remote::FetchRemoteContinuation::LaunchCheckout,
        ));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let rendered_with_remote: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            rendered_with_remote.contains("upstream"),
            "expected fetch remote popup to render over agent list, got:\n{rendered_with_remote}"
        );
    }

    #[test]
    fn typing_capital_q_in_url_selector_or_agent_list_search_does_not_quit() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 1)];
        app.screen = Screen::Review(0);
        app.url_selector_open = true;
        app.url_selector_searching = true;

        assert!(app.is_text_input_active());
        app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT));
        assert!(app.running, "typing Q in URL selector search must not quit");
        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));
        assert!(
            !app.help_open,
            "typing ? in URL selector search must not open help"
        );

        app.url_selector_open = false;
        app.url_selector_searching = false;
        app.screen = Screen::List;
        app.agent_list.open = true;
        app.agent_list.search.start_editing();

        assert!(app.is_text_input_active());
        app.handle_key(KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT));
        assert!(app.running, "typing Q in agent list search must not quit");
        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));
        assert!(
            !app.help_open,
            "typing ? in agent list search must not open help"
        );
    }

    #[test]
    fn config_warning_is_recorded_in_flash_and_error_log_on_startup() {
        let app = App::build_base_app(
            test_local_repo(),
            LoadedAppConfig {
                config: Config::default(),
                config_warning: Some("Could not parse config.toml (using defaults)".into()),
                theme: resolve_theme(None),
                diff_view_mode: DiffViewMode::Unified,
                draft_filter: DraftFilter::All,
                hide_muted: false,
                pr_owner_filter: crate::types::PrOwnerFilter::all(),
                ci_filter: CiFilter::all(),
                diff_ignore_whitespace: false,
                diff_filter: DiffFilter::All,
                hide_viewed: true,
                hide_generated: false,
                hide_resolved_comments: true,
                comment_list_sort_key: CommentSortKey::Created,
                comment_list_sort_dir: SortDir::Asc,
                density_mode: DensityMode::Signal,
                diff_wrap_lines: false,
            },
        );

        assert_eq!(
            app.flash_message(),
            Some("Could not parse config.toml (using defaults)")
        );
        assert!(
            app.error_log
                .front()
                .is_some_and(|msg| msg.contains("config.toml"))
        );
    }

    #[test]
    fn flash_message_draws_above_open_popups() {
        use ratatui::{Terminal, backend::TestBackend};

        let render_text = |app: &App| -> String {
            let mut terminal = Terminal::new(TestBackend::new(80, 14)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect()
        };

        // Review popup (help) previously rendered after draw_flash_message.
        let mut app = App::new_test(test_local_repo());
        app.loading = false;
        app.pull_requests = vec![PullRequest::for_test("Sixeight", "rui", 1)];
        app.screen = Screen::Review(0);
        app.help_open = true;
        app.set_flash_message_for_test("Auto-merge enabled".to_string());
        let review_rendered = render_text(&app);
        assert!(
            review_rendered.contains("✓ Auto-merge enabled"),
            "flash toast should stay visible above review popups"
        );

        // Top-level App::draw overlays (which-key, task log) also must not hide the flash toast.
        app.screen = Screen::List;
        app.help_open = false;
        app.start_prefix(PendingPrefix::Filter);
        app.reveal_pending_prefix_now();
        let which_key_rendered = render_text(&app);
        assert!(
            which_key_rendered.contains("✓ Auto-merge enabled"),
            "flash toast should stay visible above which-key overlay"
        );

        app.clear_pending_prefix();
        app.task_log_open = true;
        let task_log_rendered = render_text(&app);
        assert!(
            task_log_rendered.contains("✓ Auto-merge enabled"),
            "flash toast should stay visible above task log popup"
        );
    }
}
