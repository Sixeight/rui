use super::search_query::ParsedSearch;
use super::*;
use std::hash::{Hash, Hasher};

fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.is_ascii() {
        let needle = needle_lower.as_bytes();
        haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

fn inbox_attention_rank(pr: &crate::types::PullRequest) -> u8 {
    let author = pr
        .primary_attention()
        .map_or(0, crate::types::PrAttention::sort_rank);
    let reviewer = pr
        .reviewer_turn()
        .map_or(0, crate::types::ReviewerTurn::sort_rank);
    author.max(reviewer)
}

pub(super) fn import_graph_fingerprint(files: &[DiffFile]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for file in files {
        file.path.hash(&mut hasher);
        for hunk in &file.hunks {
            hunk.header.hash(&mut hasher);
            for line in &hunk.lines {
                match line {
                    DiffLine::Added(text) => {
                        0u8.hash(&mut hasher);
                        text.hash(&mut hasher);
                    }
                    DiffLine::Removed(text) => {
                        1u8.hash(&mut hasher);
                        text.hash(&mut hasher);
                    }
                    DiffLine::Context(text) => {
                        2u8.hash(&mut hasher);
                        text.hash(&mut hasher);
                    }
                    DiffLine::Header(text) => {
                        3u8.hash(&mut hasher);
                        text.hash(&mut hasher);
                    }
                }
            }
        }
    }
    hasher.finish()
}

impl App {
    pub fn visible_prs(&self) -> Rc<Vec<usize>> {
        let awaiting_input_agents = self.awaiting_input_agents();
        {
            let cache = self.cached_visible_prs.borrow();
            if let Some(ref c) = *cache
                && c.search_query == self.search.query()
                && c.ci_filter == self.ci_filter
                && c.draft_filter == self.draft_filter
                && c.hide_muted == self.hide_muted
                && c.pr_owner_filter == self.pr_owner_filter
                && c.pr_list_scope == self.pr_list_scope
                && c.show_pr_history == self.show_pr_history
                && c.attention_filter == self.attention_filter
                && c.sort_key == self.sort_key
                && c.sort_dir == self.sort_dir
                && c.pr_version == self.versions.prs()
                && c.awaiting_input_agents == awaiting_input_agents
            {
                return Rc::clone(&c.value);
            }
        }

        let (visible, collapsed_groups) = self.compute_pr_sections();
        let list_rows = Rc::new(self.build_pr_list_rows(&visible, &collapsed_groups));
        let result = Rc::new(visible);
        *self.cached_visible_prs.borrow_mut() = Some(VisiblePrsCache {
            search_query: self.search.query().to_string(),
            ci_filter: self.ci_filter.clone(),
            draft_filter: self.draft_filter,
            hide_muted: self.hide_muted,
            pr_owner_filter: self.pr_owner_filter.clone(),
            pr_list_scope: self.pr_list_scope,
            show_pr_history: self.show_pr_history,
            attention_filter: self.attention_filter,
            sort_key: self.sort_key,
            sort_dir: self.sort_dir,
            pr_version: self.versions.prs(),
            awaiting_input_agents,
            value: Rc::clone(&result),
            collapsed_groups: Rc::new(collapsed_groups),
            list_rows,
        });
        result
    }

    /// Folded group sections of the current list, in the order they are drawn.
    pub fn collapsed_pr_groups(&self) -> Rc<Vec<CollapsedPrGroup>> {
        self.visible_prs();
        self.cached_visible_prs
            .borrow()
            .as_ref()
            .map_or_else(Default::default, |cache| Rc::clone(&cache.collapsed_groups))
    }

    #[cfg(test)]
    fn compute_visible_prs(&self) -> Vec<usize> {
        self.compute_pr_sections().0
    }

    fn compute_pr_sections(&self) -> (Vec<usize>, Vec<CollapsedPrGroup>) {
        let mut indices: Vec<usize> = if self.search.query().is_empty() {
            (0..self.pull_requests.len()).collect()
        } else {
            let parsed = ParsedSearch::parse(self.search.query());
            let label_groups = parsed.label_groups();
            let authors = parsed.authors();
            let free = parsed.free_text().to_lowercase();

            let label_groups_lower: Vec<Vec<String>> = label_groups
                .iter()
                .map(|g| g.iter().map(|l| l.to_lowercase()).collect())
                .collect();
            let authors_lower: Vec<String> = authors.iter().map(|a| a.to_lowercase()).collect();

            let free_is_digits = !free.is_empty() && free.bytes().all(|b| b.is_ascii_digit());
            let free_has_slash = free.contains('/');

            self.pull_requests
                .iter()
                .enumerate()
                .filter(|(_, pr)| {
                    for group in &label_groups_lower {
                        let matched = group.iter().any(|lbl_lower| {
                            pr.labels
                                .iter()
                                .any(|l| contains_ignore_case(&l.name, lbl_lower))
                        });
                        if !matched {
                            return false;
                        }
                    }
                    if !authors_lower.is_empty() {
                        let matched = authors_lower
                            .iter()
                            .any(|a| contains_ignore_case(&pr.author, a));
                        if !matched {
                            return false;
                        }
                    }
                    if !free.is_empty() {
                        (!self.show_pr_history
                            && self
                                .pr_groups
                                .group_of(pr.number)
                                .is_some_and(|name| contains_ignore_case(name, &free)))
                            || contains_ignore_case(&pr.title, &free)
                            || if free_has_slash {
                                contains_ignore_case(&pr.full_repo(), &free)
                            } else {
                                contains_ignore_case(&pr.owner, &free)
                                    || contains_ignore_case(&pr.repo, &free)
                            }
                            || contains_ignore_case(&pr.author, &free)
                            || (free_is_digits && pr.number.to_string().contains(&free))
                            || pr
                                .labels
                                .iter()
                                .any(|l| contains_ignore_case(&l.name, &free))
                    } else {
                        true
                    }
                })
                .map(|(i, _)| i)
                .collect()
        };
        indices.retain(|&i| {
            let pr = &self.pull_requests[i];
            if self.show_pr_history {
                pr.is_author
            } else {
                pr.state == crate::types::PrState::Open
            }
        });
        let awaiting_input: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|&i| self.agent_awaits_input(&self.pull_requests[i]))
            .collect();
        if !self.ci_filter.is_all() {
            let prs = &self.pull_requests;
            indices.retain(|&i| self.ci_filter.matches(prs[i].checks_state));
        }
        match self.draft_filter {
            DraftFilter::All => {}
            DraftFilter::Open => {
                let prs = &self.pull_requests;
                indices.retain(|&i| !prs[i].draft);
            }
            DraftFilter::Draft => {
                let prs = &self.pull_requests;
                indices.retain(|&i| prs[i].draft);
            }
        }
        if self.hide_muted {
            let prs = &self.pull_requests;
            indices.retain(|&i| !self.muted_prs.contains(&prs[i].number));
        }
        // While All/Other is selected but we still only have an involved-scoped
        // fetch, skip owner filtering so the list doesn't go empty mid-upgrade.
        let owner_filter_ready = !self.pr_owner_filter.requires_all_open_prs()
            || self.pr_list_scope == crate::types::PrListScope::AllOpen;
        if owner_filter_ready && !self.pr_owner_filter.is_all() {
            let prs = &self.pull_requests;
            indices.retain(|&i| self.pr_owner_filter.matches_pr(&prs[i]));
        }
        if self.attention_filter != AttentionFilter::All {
            let prs = &self.pull_requests;
            indices.retain(|&i| self.attention_filter.matches(&prs[i]));
        }
        for index in awaiting_input {
            if !indices.contains(&index) {
                indices.push(index);
            }
        }
        let prs = &self.pull_requests;
        let key = self.sort_key;
        let desc = self.sort_dir == SortDir::Desc;
        indices.sort_by(|&a, &b| {
            let primary = match key {
                SortKey::Attention => inbox_attention_rank(&prs[a])
                    .cmp(&inbox_attention_rank(&prs[b]))
                    .then_with(|| {
                        prs[a]
                            .effective_updated_at()
                            .cmp(prs[b].effective_updated_at())
                    })
                    .then_with(|| prs[a].created_at.cmp(&prs[b].created_at)),
                SortKey::Updated => prs[a]
                    .effective_updated_at()
                    .cmp(prs[b].effective_updated_at())
                    .then_with(|| prs[a].created_at.cmp(&prs[b].created_at)),
                SortKey::Created => prs[a].created_at.cmp(&prs[b].created_at).then_with(|| {
                    prs[a]
                        .effective_updated_at()
                        .cmp(prs[b].effective_updated_at())
                }),
                SortKey::Author => prs[a]
                    .author
                    .to_lowercase()
                    .cmp(&prs[b].author.to_lowercase()),
            };
            let ord = if desc { primary.reverse() } else { primary };
            let ord = if key == SortKey::Author {
                ord.then_with(|| {
                    prs[b]
                        .effective_updated_at()
                        .cmp(prs[a].effective_updated_at())
                })
                .then_with(|| prs[b].created_at.cmp(&prs[a].created_at))
            } else {
                ord
            };
            ord.then_with(|| prs[a].number.cmp(&prs[b].number))
        });
        if self.show_pr_history {
            return (indices, Vec::new());
        }
        let mut sections: Vec<Vec<usize>> = Vec::new();
        for index in indices {
            let rank = self.pr_groups.section_rank(prs[index].number);
            if sections.len() <= rank {
                sections.resize_with(rank + 1, Vec::new);
            }
            sections[rank].push(index);
        }
        let mut visible = Vec::new();
        let mut collapsed_groups = Vec::new();
        for section in sections {
            let group = section
                .first()
                .and_then(|&index| self.pr_groups.group_of(prs[index].number));
            match group {
                Some(name)
                    if self.pr_groups.is_collapsed(name) && self.search.query().is_empty() =>
                {
                    collapsed_groups.push(CollapsedPrGroup {
                        name: name.to_string(),
                        count: section.len(),
                        before: visible.len(),
                    });
                }
                _ => visible.extend(group_stacked_prs(section, prs)),
            }
        }
        (visible, collapsed_groups)
    }

    pub fn visible_files(&self) -> Rc<Vec<usize>> {
        let related_source_root = self.related_source_root();
        {
            let cache = self.cached_visible_files.borrow();
            if let Some(ref c) = *cache
                && c.search_query == self.search.query()
                && c.diff_filter == self.diff_filter
                && c.language_filter == self.language_filter
                && c.hide_generated == self.hide_generated
                && c.hide_viewed == self.hide_viewed
                && c.ignore_whitespace == self.diff_ignore_whitespace
                && c.collapsed_version == self.versions.collapsed()
                && c.file_sort_key == self.file_sort_key
                && c.file_sort_dir == self.file_sort_dir
                && c.file_list_view_mode == self.file_list_view_mode
                && c.file_version == self.versions.files()
                && c.related_source_root == related_source_root
            {
                return Rc::clone(&c.value);
            }
        }

        let result = Rc::new(self.compute_visible_files());
        *self.cached_visible_files.borrow_mut() = Some(VisibleFilesCache {
            search_query: self.search.query().to_string(),
            diff_filter: self.diff_filter,
            language_filter: self.language_filter.clone(),
            hide_generated: self.hide_generated,
            hide_viewed: self.hide_viewed,
            ignore_whitespace: self.diff_ignore_whitespace,
            collapsed_version: self.versions.collapsed(),
            file_sort_key: self.file_sort_key,
            file_sort_dir: self.file_sort_dir,
            file_list_view_mode: self.file_list_view_mode,
            file_version: self.versions.files(),
            related_source_root,
            value: Rc::clone(&result),
        });
        result
    }

    /// Import and symbol edges for `files`, memoised on paths, content, and source root.
    ///
    /// Beyond `MAX_FILES_FOR_IMPORT_GRAPH` the graph costs seconds to build on
    /// the drawing thread, so Deps sorting falls back to its path/category
    /// ordering without it.
    fn import_edges(&self, files: &[DiffFile]) -> Rc<Vec<(usize, usize)>> {
        const MAX_FILES_FOR_IMPORT_GRAPH: usize = 400;

        let source_root = self.related_source_root();
        let active_files = self.diff_files();
        let is_active_slice = std::ptr::eq(files.as_ptr(), active_files.as_ptr())
            && files.len() == active_files.len();
        let files_ptr = files.as_ptr() as usize;
        let files_len = files.len();

        if is_active_slice {
            let cache = self.cached_import_edges.borrow();
            if let Some(ref cached) = *cache
                && cached.source_root == source_root
                && cached.fast_file_version == Some(self.versions.files())
                && cached.fast_files_ptr == files_ptr
                && cached.fast_files_len == files_len
            {
                return Rc::clone(&cached.value);
            }
        }

        let content_fingerprint = import_graph_fingerprint(files);
        {
            let mut cache = self.cached_import_edges.borrow_mut();
            if let Some(ref mut cached) = *cache
                && cached.source_root == source_root
                && cached.content_fingerprint == content_fingerprint
                && cached.paths.iter().eq(files.iter().map(|file| &file.path))
            {
                if is_active_slice {
                    cached.fast_file_version = Some(self.versions.files());
                    cached.fast_files_ptr = files_ptr;
                    cached.fast_files_len = files_len;
                }
                return Rc::clone(&cached.value);
            }
        }

        let too_large = files.len() > MAX_FILES_FOR_IMPORT_GRAPH;
        if too_large {
            self.import_graph_skipped.set(true);
        }
        let value = Rc::new(if too_large {
            Vec::new()
        } else {
            crate::related::import_dependency_edges_with_analyzer(
                files,
                source_root.as_deref(),
                self.pipeline_context.source_analyzer(),
            )
        });
        *self.cached_import_edges.borrow_mut() = Some(ImportEdgesCache {
            paths: files.iter().map(|file| file.path.clone()).collect(),
            source_root,
            content_fingerprint,
            fast_file_version: is_active_slice.then_some(self.versions.files()),
            fast_files_ptr: files_ptr,
            fast_files_len: files_len,
            value: Rc::clone(&value),
        });
        value
    }

    pub(crate) fn cached_import_edges(&self) -> Rc<Vec<(usize, usize)>> {
        self.import_edges(self.diff_files())
    }

    pub(super) fn related_source_root(&self) -> Option<PathBuf> {
        if self.local_mode {
            Some(self.local_repo.root.clone())
        } else {
            self.worktree_path.clone()
        }
    }

    fn compute_visible_files(&self) -> Vec<usize> {
        let files = self.diff_files();
        let q = self.search.query().to_lowercase();
        let indices = super::file_list::filtered_file_indices(files, |_, file| {
            (match self.diff_filter {
                DiffFilter::All => true,
                DiffFilter::Impl => !file.is_test,
                DiffFilter::Tests => file.is_test,
            }) && self
                .language_filter
                .as_ref()
                .is_none_or(|language| find_syntax(&file.path, syntax_set()).name == *language)
                && (!self.hide_generated || !file.generated)
                && (!self.hide_viewed || !file.viewed || file.generated)
                && (q.is_empty() || file.path.to_lowercase().contains(&q))
                && (self.collapsed_dirs.is_empty()
                    || !self
                        .collapsed_dirs
                        .contains(file.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")))
        });

        let low_signal_indices: HashSet<usize> = indices
            .iter()
            .copied()
            .filter(|&index| {
                let signal = self.file_signal(index);
                signal.is_low_signal() || signal.is_mechanical()
            })
            .collect();

        let import_edges =
            (self.file_sort_key == FileSortKey::Deps).then(|| self.import_edges(files));
        super::file_list::order_file_indices(
            indices,
            files,
            super::file_list::FileListOrderOptions {
                sort_key: self.file_sort_key,
                sort_dir: self.file_sort_dir,
                view_mode: self.file_list_view_mode,
                moved: self.moved_code(),
                import_edges: import_edges.as_deref().map_or(&[], |edges| edges),
                low_signal_indices: &low_signal_indices,
            },
        )
    }

    pub(super) fn preserve_file_list_position_after_reorder(
        &mut self,
        previous_items: &[FileListNavItem],
    ) {
        let current_item = self.current_nav_item();
        let Some(previous_position) = previous_items.iter().position(|item| item == &current_item)
        else {
            return;
        };
        let items = self.file_list_nav_items();
        if previous_items == items.as_slice() {
            return;
        }
        let same_items = previous_items.len() == items.len()
            && previous_items.iter().cloned().collect::<HashSet<_>>()
                == items.iter().cloned().collect::<HashSet<_>>();
        if !same_items {
            return;
        }
        let Some(item) = items.get(previous_position) else {
            return;
        };
        if item != &current_item {
            self.apply_nav_selection(item);
        }
    }

    pub(super) fn clamp_selection(&mut self) {
        match self.screen {
            Screen::List => {
                if let Some(name) = self.focused_pr_group.as_deref() {
                    if self.pr_list_rows().iter().any(|row| {
                        matches!(row,
                        super::pr_sections::PrListRow::Group { name: group, .. } if group == name)
                    }) {
                        return;
                    }
                    self.focused_pr_group = None;
                }
                let visible = self.visible_prs();
                if !visible.contains(&self.selected_index) {
                    self.selected_index = visible.first().copied().unwrap_or(0);
                    if visible.is_empty()
                        && let Some(row) = self.pr_list_rows().first()
                    {
                        self.select_pr_list_row(row);
                    }
                }
            }
            Screen::Review(_) => {
                self.focused_dir = None;
                let visible = self.visible_files();
                if visible.is_empty() {
                    if self.has_conversation_entry() && self.pr_panel_view == PrPanelView::None {
                        self.pr_panel_view = PrPanelView::Conversation;
                        self.reset_diff_scroll();
                    }
                } else if !visible.contains(&self.diff_file_index) {
                    self.diff_file_index = visible.first().copied().unwrap_or(0);
                    self.reset_diff_scroll();
                }
            }
        }
    }
}

fn group_stacked_prs(indices: Vec<usize>, prs: &[PullRequest]) -> Vec<usize> {
    let parent_by_child = crate::types::stack_parent_indices(&indices, prs);
    let mut children_by_parent: HashMap<usize, Vec<usize>> = HashMap::new();
    for (&child_index, &parent_index) in &parent_by_child {
        children_by_parent
            .entry(parent_index)
            .or_default()
            .push(child_index);
    }
    let sorted_position: HashMap<usize, usize> = indices
        .iter()
        .enumerate()
        .map(|(position, &index)| (index, position))
        .collect();
    for children in children_by_parent.values_mut() {
        children.sort_by_key(|child| sorted_position[child]);
    }

    fn append_stack(
        index: usize,
        children_by_parent: &HashMap<usize, Vec<usize>>,
        visited: &mut HashSet<usize>,
        grouped: &mut Vec<usize>,
    ) {
        if !visited.insert(index) {
            return;
        }
        grouped.push(index);
        if let Some(children) = children_by_parent.get(&index) {
            for &child in children {
                append_stack(child, children_by_parent, visited, grouped);
            }
        }
    }

    let mut grouped = Vec::with_capacity(indices.len());
    let mut visited = HashSet::with_capacity(indices.len());
    for &index in &indices {
        if !parent_by_child.contains_key(&index) {
            append_stack(index, &children_by_parent, &mut visited, &mut grouped);
        }
    }
    for index in indices {
        append_stack(index, &children_by_parent, &mut visited, &mut grouped);
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moved::{MovedCodeMap, detect_moved_code};
    use crate::types::{ChecksState, PrOwnerFilter, PrOwnerKind, PullRequest, ReviewState};

    fn make_pr(number: u64, review_state: ReviewState) -> PullRequest {
        PullRequest {
            owner: "owner".to_string(),
            repo: "repo".to_string(),
            number,
            title: format!("PR {number}"),
            body: String::new(),
            author: "author".to_string(),
            is_author: review_state == ReviewState::Mine,
            is_assignee: false,
            state: crate::types::PrState::Open,
            created_at: "2024-01-01T00:00:00Z".to_string(),
            updated_at: "2024-01-01T00:00:00Z".to_string(),
            closed_at: None,
            checks_state: ChecksState::Unknown,
            status_hydrated: false,
            details_hydrated: false,
            labels: Vec::new(),
            review_state,
            draft: false,
            reviewers: Vec::new(),
            check_runs: Vec::new(),
            head_ref_name: String::new(),
            head_oid: String::new(),
            base_ref_name: String::new(),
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

    fn test_app() -> App {
        App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    #[test]
    fn pr_history_shows_only_authored_prs_and_invalidates_visibility_cache() {
        let mut app = test_app();
        let mut merged = make_pr(2, ReviewState::Mine);
        merged.state = crate::types::PrState::Merged;
        let mut closed = make_pr(3, ReviewState::Mine);
        closed.state = crate::types::PrState::Closed;
        let mut assigned = make_pr(4, ReviewState::Reviewed);
        assigned.is_assignee = true;
        assigned.state = crate::types::PrState::Merged;
        app.pull_requests = vec![make_pr(1, ReviewState::Mine), merged, closed, assigned];
        app.pr_owner_filter = PrOwnerFilter::all();
        app.pr_list_scope = PrListScope::Mine;
        app.sort_key = SortKey::Updated;

        assert_eq!(app.visible_prs().as_ref(), &vec![0]);
        app.show_pr_history = true;
        assert_eq!(app.visible_prs().as_ref(), &vec![0, 1, 2]);
        app.show_pr_history = false;
        assert_eq!(app.visible_prs().as_ref(), &vec![0]);
    }

    #[test]
    fn requested_owner_filter_excludes_mine_prs() {
        let mut app = test_app();
        app.pull_requests = vec![
            make_pr(1, ReviewState::Requested),
            make_pr(2, ReviewState::Mine),
            make_pr(3, ReviewState::Other),
        ];
        app.pr_owner_filter = PrOwnerFilter::single(PrOwnerKind::Requested);

        let visible = app.visible_prs();

        assert_eq!(visible.as_ref(), &vec![0]);
    }

    #[test]
    fn other_filter_waits_for_all_open_scope_before_hiding_involved_prs() {
        let mut app = test_app();
        app.pull_requests = vec![
            make_pr(1, ReviewState::Requested),
            make_pr(2, ReviewState::Mine),
        ];
        app.pr_list_scope = crate::types::PrListScope::Involved;
        app.pr_owner_filter = PrOwnerFilter::single(PrOwnerKind::Other);

        // Involved-only data + Other filter would be empty; keep showing until upgrade.
        assert_eq!(app.compute_visible_prs(), vec![0, 1]);

        app.pr_list_scope = crate::types::PrListScope::AllOpen;
        app.pull_requests.push(make_pr(3, ReviewState::Other));
        assert_eq!(app.compute_visible_prs(), vec![2]);
    }

    #[test]
    fn mine_owner_filter_excludes_assigned_prs() {
        let mut app = test_app();
        let mut assigned = make_pr(1, ReviewState::Mine);
        assigned.is_author = false;
        assigned.is_assignee = true;
        app.pull_requests = vec![assigned];
        app.pr_owner_filter = crate::types::PrOwnerFilter::single(crate::types::PrOwnerKind::Mine);

        assert!(app.compute_visible_prs().is_empty());
    }

    #[test]
    fn actionable_filter_keeps_failed_and_loading_authored_prs() {
        let mut app = test_app();
        let mut failed = make_pr(1, ReviewState::Mine);
        failed.status_hydrated = true;
        failed.unresolved_threads_hydrated = true;
        failed.checks_state = ChecksState::Failure;
        let loading = make_pr(2, ReviewState::Mine);
        let mut waiting = make_pr(3, ReviewState::Mine);
        waiting.status_hydrated = true;
        waiting.unresolved_threads_hydrated = true;
        waiting.checks_state = ChecksState::Pending;
        app.pull_requests = vec![failed, loading, waiting];
        app.attention_filter = AttentionFilter::Actionable;

        assert_eq!(app.compute_visible_prs(), vec![0, 1]);
    }

    fn set_agent_state(app: &mut App, number: u64, state: &str) {
        let identity = super::super::background_agent::agent_identity("owner", "repo", number);
        app.available_background_agents.insert(identity.clone());
        app.background_agent_states.insert(identity, state.into());
    }

    #[test]
    fn pr_whose_agent_needs_input_passes_every_list_filter() {
        let mut app = test_app();
        let mut blocked = make_pr(1, ReviewState::Other);
        blocked.draft = true;
        blocked.checks_state = ChecksState::Failure;
        app.pull_requests = vec![blocked, make_pr(2, ReviewState::Mine)];
        app.muted_prs.insert(1);
        app.hide_muted = true;
        app.ci_filter = CiFilter::single(crate::types::CiState::Passed);
        app.draft_filter = DraftFilter::Open;
        app.pr_owner_filter = PrOwnerFilter::single(PrOwnerKind::Mine);
        app.attention_filter = AttentionFilter::Actionable;
        set_agent_state(&mut app, 2, "working");
        assert!(app.compute_visible_prs().is_empty());

        set_agent_state(&mut app, 1, "blocked");

        assert_eq!(app.compute_visible_prs(), vec![0]);
    }

    #[test]
    fn agent_input_wait_does_not_bring_back_closed_prs_or_bypass_search() {
        let mut app = test_app();
        let mut closed = make_pr(1, ReviewState::Mine);
        closed.state = crate::types::PrState::Closed;
        app.pull_requests = vec![closed, make_pr(2, ReviewState::Mine)];
        set_agent_state(&mut app, 1, "blocked");
        set_agent_state(&mut app, 2, "blocked");
        app.search.text = ratatui_textarea::TextArea::from(["PR 1"]);

        assert!(app.compute_visible_prs().is_empty());
    }

    #[test]
    fn agent_state_changes_refresh_the_cached_pr_list() {
        let mut app = test_app();
        app.pull_requests = vec![make_pr(1, ReviewState::Mine)];
        app.draft_filter = DraftFilter::Draft;
        assert!(app.visible_prs().is_empty());

        set_agent_state(&mut app, 1, "blocked");
        assert_eq!(app.visible_prs().as_ref(), &vec![0]);

        set_agent_state(&mut app, 1, "working");
        assert!(app.visible_prs().is_empty());
    }

    #[test]
    fn input_wait_moving_to_a_same_numbered_pr_in_another_repo_refreshes_the_list() {
        let mut app = test_app();
        let mut other_repo = make_pr(1, ReviewState::Mine);
        other_repo.repo = "other".to_string();
        app.pull_requests = vec![make_pr(1, ReviewState::Mine), other_repo];
        app.draft_filter = DraftFilter::Draft;
        set_agent_state(&mut app, 1, "blocked");
        assert_eq!(app.visible_prs().as_ref(), &vec![0]);

        app.background_agent_states.clear();
        let identity = super::super::background_agent::agent_identity("owner", "other", 1);
        app.available_background_agents.insert(identity.clone());
        app.background_agent_states
            .insert(identity, "blocked".into());

        assert_eq!(app.visible_prs().as_ref(), &vec![1]);
    }

    #[test]
    fn attention_sort_puts_respond_before_ready() {
        let mut app = test_app();
        let mut ready = make_pr(1, ReviewState::Mine);
        ready.status_hydrated = true;
        ready.unresolved_threads_hydrated = true;
        ready.merge_state_status = Some("CLEAN".to_string());
        let mut respond = make_pr(2, ReviewState::Mine);
        respond.status_hydrated = true;
        respond.unresolved_threads_hydrated = true;
        respond.unresolved_review_thread_count = 1;
        app.pull_requests = vec![ready, respond];
        app.sort_key = SortKey::Attention;
        app.sort_dir = SortDir::Desc;

        assert_eq!(app.compute_visible_prs(), vec![1, 0]);
    }

    #[test]
    fn attention_sort_puts_a_review_to_unblock_before_my_respond_when_desc() {
        let mut app = test_app();
        let mut respond = make_pr(1, ReviewState::Mine);
        respond.status_hydrated = true;
        respond.unresolved_threads_hydrated = true;
        respond.unresolved_review_thread_count = 1;
        let mut unblock = make_pr(2, ReviewState::Requested);
        unblock.status_hydrated = true;
        unblock.checks_state = crate::types::ChecksState::Success;
        app.pull_requests = vec![respond, unblock];
        app.sort_key = SortKey::Attention;
        app.sort_dir = SortDir::Desc;

        assert_eq!(app.compute_visible_prs(), vec![1, 0]);
    }

    #[test]
    fn attention_sort_puts_a_blocked_review_above_rows_with_no_attention() {
        let mut app = test_app();
        let idle = make_pr(1, ReviewState::Other);
        let mut blocked = make_pr(2, ReviewState::Requested);
        blocked.status_hydrated = true;
        blocked.checks_state = crate::types::ChecksState::Failure;
        app.pull_requests = vec![idle, blocked];
        app.sort_key = SortKey::Attention;
        app.sort_dir = SortDir::Desc;

        assert_eq!(app.compute_visible_prs(), vec![1, 0]);
    }

    #[test]
    fn hydrated_zero_thread_pr_is_waiting_instead_of_loading() {
        let mut pr = make_pr(1, ReviewState::Mine);
        pr.status_hydrated = true;
        pr.unresolved_threads_hydrated = true;
        pr.merge_state_status = Some("BLOCKED".to_string());

        assert_eq!(
            pr.primary_attention(),
            Some(crate::types::PrAttention::Waiting)
        );
    }

    #[test]
    fn stacked_prs_follow_their_parent_regardless_of_sort_direction() {
        let mut app = test_app();
        let mut parent = make_pr(1, ReviewState::Mine);
        parent.head_ref_name = "stack/parent".to_string();
        parent.updated_at = "2024-01-01T00:00:00Z".to_string();
        let mut child = make_pr(2, ReviewState::Mine);
        child.head_ref_name = "stack/child".to_string();
        child.base_ref_name = "stack/parent".to_string();
        child.updated_at = "2024-01-03T00:00:00Z".to_string();
        let mut unrelated = make_pr(3, ReviewState::Mine);
        unrelated.head_ref_name = "unrelated".to_string();
        unrelated.updated_at = "2024-01-02T00:00:00Z".to_string();
        app.pull_requests = vec![parent, child, unrelated];

        app.sort_dir = SortDir::Asc;
        assert_eq!(app.compute_visible_prs(), vec![0, 1, 2]);

        app.sort_dir = SortDir::Desc;
        assert_eq!(app.compute_visible_prs(), vec![2, 0, 1]);
    }

    #[test]
    fn stacked_prs_keep_a_multilevel_stack_together() {
        let mut app = test_app();
        let mut parent = make_pr(1, ReviewState::Mine);
        parent.head_ref_name = "stack/parent".to_string();
        let mut child = make_pr(2, ReviewState::Mine);
        child.head_ref_name = "stack/child".to_string();
        child.base_ref_name = "stack/parent".to_string();
        let mut grandchild = make_pr(3, ReviewState::Mine);
        grandchild.head_ref_name = "stack/grandchild".to_string();
        grandchild.base_ref_name = "stack/child".to_string();
        app.pull_requests = vec![grandchild, child, parent];

        assert_eq!(app.compute_visible_prs(), vec![2, 1, 0]);
    }

    #[test]
    fn grouped_prs_follow_ungrouped_prs_in_group_order() {
        let mut app = test_app();
        app.pull_requests = (1..=4).map(|n| make_pr(n, ReviewState::Mine)).collect();
        app.pr_groups.assign(1, Some("Later")).unwrap();
        app.pr_groups.assign(2, Some("Waiting CI")).unwrap();
        app.pr_groups.assign(3, Some("Later")).unwrap();
        app.sort_dir = SortDir::Asc;

        assert_eq!(app.compute_visible_prs(), vec![3, 0, 2, 1]);
    }

    #[test]
    fn section_search_reveals_matches_and_preserves_folding() {
        let mut app = test_app();
        app.pull_requests = (1..=3).map(|n| make_pr(n, ReviewState::Mine)).collect();
        app.pr_groups.assign(1, Some("PROJ-1234 Catalog")).unwrap();
        app.pr_groups.assign(2, Some("PROJ-1234 Catalog")).unwrap();
        app.pr_groups.toggle_collapsed("PROJ-1234 Catalog");
        textarea_set(&mut app.search.text, "proj-1234");

        assert_eq!(app.visible_prs().as_ref(), &[0, 1]);
        assert!(app.collapsed_pr_groups().is_empty());
        assert!(app.pr_groups.is_collapsed("PROJ-1234 Catalog"));
        app.search.clear_query();
        assert_eq!(app.visible_prs().as_ref(), &[2]);
        assert_eq!(app.collapsed_pr_groups()[0].count, 2);
    }

    #[test]
    fn stacked_child_in_another_group_leads_its_own_section() {
        let mut app = test_app();
        let mut parent = make_pr(1, ReviewState::Mine);
        parent.head_ref_name = "stack/parent".to_string();
        let mut child = make_pr(2, ReviewState::Mine);
        child.head_ref_name = "stack/child".to_string();
        child.base_ref_name = "stack/parent".to_string();
        let mut unrelated = make_pr(3, ReviewState::Mine);
        unrelated.head_ref_name = "unrelated".to_string();
        app.pull_requests = vec![parent, child, unrelated];
        app.pr_groups.assign(2, Some("Later")).unwrap();
        app.sort_dir = SortDir::Asc;

        assert_eq!(app.compute_visible_prs(), vec![0, 2, 1]);
    }

    #[test]
    fn collapsed_group_leaves_only_its_header_after_the_visible_rows() {
        let mut app = test_app();
        app.pull_requests = (1..=4).map(|n| make_pr(n, ReviewState::Mine)).collect();
        app.pr_groups.assign(1, Some("Later")).unwrap();
        app.pr_groups.assign(3, Some("Later")).unwrap();
        app.pr_groups.toggle_collapsed("Later");
        app.sort_dir = SortDir::Asc;

        assert_eq!(app.visible_prs().as_ref(), &vec![1, 3]);
        assert_eq!(
            app.collapsed_pr_groups().as_ref(),
            &vec![CollapsedPrGroup {
                name: "Later".to_string(),
                count: 2,
                before: 2,
            }]
        );
    }

    #[test]
    fn collapsed_group_header_counts_only_prs_left_by_the_filters() {
        let mut app = test_app();
        app.pull_requests = (1..=3).map(|n| make_pr(n, ReviewState::Mine)).collect();
        app.pull_requests[1].draft = true;
        app.pr_groups.assign(1, Some("Later")).unwrap();
        app.pr_groups.assign(2, Some("Later")).unwrap();
        app.pr_groups.toggle_collapsed("Later");
        app.draft_filter = DraftFilter::Open;

        assert_eq!(app.collapsed_pr_groups()[0].count, 1);
    }

    #[test]
    fn pr_history_ignores_groups() {
        let mut app = test_app();
        app.pull_requests = (1..=2).map(|n| make_pr(n, ReviewState::Mine)).collect();
        app.pr_groups.assign(1, Some("Later")).unwrap();
        app.show_pr_history = true;
        app.sort_dir = SortDir::Asc;

        assert_eq!(app.compute_visible_prs(), vec![0, 1]);
    }

    #[test]
    fn pr_history_updated_sort_does_not_reorder_by_stack() {
        let mut app = test_app();
        let mut parent = make_pr(1, ReviewState::Mine);
        parent.state = crate::types::PrState::Merged;
        parent.head_ref_name = "stack/parent".to_string();
        parent.stack_number = Some(10);
        parent.stack_position = Some(1);
        parent.updated_at = "2026-12-01T00:00:00Z".to_string();

        let mut child = make_pr(2, ReviewState::Mine);
        child.state = crate::types::PrState::Merged;
        child.head_ref_name = "stack/child".to_string();
        child.base_ref_name = "stack/parent".to_string();
        child.stack_number = Some(10);
        child.stack_position = Some(2);
        child.updated_at = "2026-12-03T00:00:00Z".to_string();

        let mut unrelated = make_pr(3, ReviewState::Mine);
        unrelated.state = crate::types::PrState::Merged;
        unrelated.head_ref_name = "unrelated".to_string();
        unrelated.updated_at = "2026-12-02T00:00:00Z".to_string();

        app.pull_requests = vec![parent, child, unrelated];
        app.show_pr_history = true;
        app.sort_key = SortKey::Updated;
        app.sort_dir = SortDir::Desc;

        assert_eq!(app.compute_visible_prs(), vec![1, 2, 0]);

        // Also ensure an updated parent does not pull an older child above newer PRs.
        app.pull_requests[0].updated_at = "2026-12-04T00:00:00Z".to_string();
        app.pull_requests[1].updated_at = "2026-12-01T00:00:00Z".to_string();
        assert_eq!(app.compute_visible_prs(), vec![0, 2, 1]);

        app.sort_dir = SortDir::Asc;
        assert_eq!(app.compute_visible_prs(), vec![1, 2, 0]);
    }

    #[test]
    fn pr_list_sort_uses_deterministic_tie_breakers() {
        let mut app = test_app();
        let mut first = make_pr(10, ReviewState::Mine);
        first.state = crate::types::PrState::Merged;
        first.created_at = "2026-12-01T00:00:00Z".to_string();
        first.updated_at = "2026-12-05T00:00:00Z".to_string();

        let mut second = make_pr(20, ReviewState::Mine);
        second.state = crate::types::PrState::Merged;
        second.created_at = "2026-12-02T00:00:00Z".to_string();
        second.updated_at = "2026-12-05T00:00:00Z".to_string();

        let mut third = make_pr(30, ReviewState::Mine);
        third.state = crate::types::PrState::Merged;
        third.created_at = "2026-12-02T00:00:00Z".to_string();
        third.updated_at = "2026-12-05T00:00:00Z".to_string();

        // Regardless of input order, ties break by created_at (in sort direction) then PR number.
        app.pull_requests = vec![first.clone(), second.clone(), third.clone()];
        app.show_pr_history = true;
        app.sort_key = SortKey::Updated;
        app.sort_dir = SortDir::Desc;
        let desc_numbers: Vec<u64> = app
            .compute_visible_prs()
            .into_iter()
            .map(|i| app.pull_requests[i].number)
            .collect();
        assert_eq!(desc_numbers, vec![20, 30, 10]);

        app.pull_requests = vec![third, first, second];
        let desc_numbers_reordered: Vec<u64> = app
            .compute_visible_prs()
            .into_iter()
            .map(|i| app.pull_requests[i].number)
            .collect();
        assert_eq!(desc_numbers_reordered, vec![20, 30, 10]);

        // Author sort with identical authors falls back to updated_at desc then number desc.
        app.pull_requests[0].updated_at = "2026-12-01T00:00:00Z".to_string(); // #30
        app.pull_requests[1].updated_at = "2026-12-03T00:00:00Z".to_string(); // #10
        app.pull_requests[2].updated_at = "2026-12-02T00:00:00Z".to_string(); // #20
        app.sort_key = SortKey::Author;
        app.sort_dir = SortDir::Asc;
        let author_numbers: Vec<u64> = app
            .compute_visible_prs()
            .into_iter()
            .map(|i| app.pull_requests[i].number)
            .collect();
        assert_eq!(author_numbers, vec![10, 20, 30]);

        // Attention sort with identical rank falls back to updated_at then number.
        app.sort_key = SortKey::Attention;
        app.sort_dir = SortDir::Desc;
        let attention_numbers: Vec<u64> = app
            .compute_visible_prs()
            .into_iter()
            .map(|i| app.pull_requests[i].number)
            .collect();
        assert_eq!(attention_numbers, vec![10, 20, 30]);
    }

    #[test]
    fn pr_history_updated_sort_uses_closed_at_for_closed_and_merged_prs() {
        let mut app = test_app();
        // Long-closed PR whose updatedAt was bumped later by e.g. head_ref_deleted.
        let mut old_closed = make_pr(36601, ReviewState::Mine);
        old_closed.state = crate::types::PrState::Closed;
        old_closed.created_at = "2026-10-07T10:49:13Z".to_string();
        old_closed.closed_at = Some("2026-10-07T12:25:33Z".to_string());
        old_closed.updated_at = "2026-12-12T01:22:17Z".to_string();

        let mut recent_merged = make_pr(42015, ReviewState::Mine);
        recent_merged.state = crate::types::PrState::Merged;
        recent_merged.created_at = "2026-12-04T08:47:12Z".to_string();
        recent_merged.closed_at = Some("2026-12-11T14:07:27Z".to_string());
        recent_merged.updated_at = "2026-12-11T14:07:31Z".to_string();

        let mut active_open = make_pr(41000, ReviewState::Mine);
        active_open.state = crate::types::PrState::Open;
        active_open.created_at = "2026-11-01T00:00:00Z".to_string();
        active_open.closed_at = None;
        active_open.updated_at = "2026-12-12T00:00:00Z".to_string();

        app.pull_requests = vec![old_closed, recent_merged, active_open];
        app.show_pr_history = true;
        app.sort_key = SortKey::Updated;
        app.sort_dir = SortDir::Desc;

        let numbers: Vec<u64> = app
            .compute_visible_prs()
            .into_iter()
            .map(|i| app.pull_requests[i].number)
            .collect();
        assert_eq!(numbers, vec![41000, 42015, 36601]);
    }

    #[test]
    fn initial_file_sort_key_is_deps() {
        let app = test_app();
        assert_eq!(app.file_sort_key, FileSortKey::Deps);
    }

    #[test]
    fn category_file_list_groups_implementation_tests_and_other_files() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_status("src/z_impl.rs", "modified"),
            DiffFile::from_status("tests/a_test.rs", "modified"),
            DiffFile::from_status("README.md", "modified"),
            DiffFile::from_status("src/a_impl.rs", "modified"),
            DiffFile::from_status("tests/z_test.rs", "modified"),
            DiffFile::from_status("Cargo.toml", "modified"),
        ];
        app.file_sort_key = FileSortKey::Path;
        app.file_list_view_mode = FileListViewMode::Categories;

        assert_eq!(app.visible_files().as_ref(), &vec![3, 0, 1, 4, 2, 5]);
    }

    #[test]
    fn deps_file_sort_without_edges_falls_back_to_category_path() {
        let mut app = test_app();
        let a = DiffFile::from_status("zeta.rs", "modified");
        let b = DiffFile::from_status("alpha.rs", "modified");
        let c = DiffFile::from_status("beta.rs", "modified");
        let d = DiffFile::from_status("gamma.rs", "modified");
        app.diff_files = vec![a, b, c, d];

        let visible = app.visible_files();

        assert_eq!(visible.as_ref(), &vec![1, 2, 3, 0]);
    }

    #[test]
    fn deps_file_sort_puts_low_signal_groups_after_regular_groups() {
        let mut app = test_app();
        let low_signal = DiffFile::from_patch(
            "a_imports.rs",
            "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
            "modified",
        );
        let regular = DiffFile::from_patch(
            "z_value.rs",
            "@@ -1,1 +1,2 @@\n context\n+let value = 1;",
            "modified",
        );
        app.diff_files = vec![low_signal, regular];

        let visible = app.visible_files();

        assert_eq!(visible.as_ref(), &vec![1, 0]);

        app.file_sort_dir = SortDir::Desc;

        assert_eq!(app.visible_files().as_ref(), &vec![1, 0]);
    }

    #[test]
    fn path_file_sort_uses_path() {
        let mut app = test_app();
        let a = DiffFile::from_status("zeta.rs", "modified");
        let b = DiffFile::from_status("alpha.rs", "modified");
        let c = DiffFile::from_status("beta.rs", "modified");
        let d = DiffFile::from_status("gamma.rs", "modified");
        app.diff_files = vec![a, b, c, d];
        app.file_sort_key = FileSortKey::Path;

        let visible = app.visible_files();

        assert_eq!(visible.as_ref(), &vec![1, 2, 3, 0]);
    }

    #[test]
    fn changing_file_sort_keeps_the_selected_list_position() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_status("c.rs", "modified"),
            DiffFile::from_status("a.rs", "modified"),
            DiffFile::from_status("b.rs", "modified"),
        ];
        app.file_sort_key = FileSortKey::Path;
        app.file_sort_dir = SortDir::Asc;
        app.diff_file_index = 1;
        app.screen = Screen::Review(0);

        assert_eq!(app.visible_files().as_ref(), &vec![1, 2, 0]);

        let previous_items = app.file_list_nav_items();
        app.file_sort_dir = SortDir::Desc;
        app.preserve_file_list_position_after_reorder(&previous_items);

        assert_eq!(app.visible_files().as_ref(), &vec![0, 2, 1]);
        assert_eq!(app.diff_file_index, 0);
    }

    #[test]
    fn file_sort_puts_low_signal_files_after_regular_files() {
        let mut app = test_app();
        let low_signal = DiffFile::from_patch(
            "a_imports.rs",
            "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
            "modified",
        );
        let regular = DiffFile::from_patch(
            "z_value.rs",
            "@@ -1,1 +1,2 @@\n context\n+let value = 1;",
            "modified",
        );
        app.diff_files = vec![low_signal, regular];
        app.file_sort_key = FileSortKey::Path;

        let visible = app.visible_files();

        assert_eq!(visible.as_ref(), &vec![1, 0]);
    }

    #[test]
    fn file_sort_puts_rename_only_files_after_regular_files() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_patch(
                "a_caller.rs",
                "@@ -1,1 +1,1 @@\n-    load_config();\n+    read_config();",
                "modified",
            ),
            DiffFile::from_patch(
                "b_core.rs",
                "@@ -1,1 +1,1 @@\n-fn load_config() {\n+fn read_config() {",
                "modified",
            ),
        ];
        app.file_sort_key = FileSortKey::Path;

        assert_eq!(app.visible_files().as_ref(), &vec![1, 0]);
    }

    #[test]
    fn language_filter_combines_with_file_type_filter() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_status("src/lib.rs", "modified"),
            DiffFile::from_status("tests/lib_test.rs", "modified"),
            DiffFile::from_status("src/index.ts", "modified"),
        ];
        app.diff_filter = DiffFilter::Impl;

        assert_eq!(app.visible_files().as_ref(), &vec![0, 2]);

        app.language_filter = Some("Rust".to_string());

        assert_eq!(app.visible_files().as_ref(), &vec![0]);
    }

    #[test]
    fn category_view_prioritizes_language_groups_over_the_selected_sort() {
        for (sort_key, expected) in [
            (FileSortKey::Path, vec![2, 0, 1, 4, 3]),
            (FileSortKey::Changes, vec![0, 2, 1, 4, 3]),
            (FileSortKey::Deps, vec![2, 0, 1, 4, 3]),
        ] {
            let mut app = test_app();
            app.diff_files = vec![
                DiffFile::from_status("src/z.rs", "modified"),
                DiffFile::from_status("src/a.ts", "modified"),
                DiffFile::from_status("src/a.rs", "modified"),
                DiffFile::from_status("tests/z.ts", "modified"),
                DiffFile::from_status("tests/a.rs", "modified"),
            ];
            app.file_list_view_mode = FileListViewMode::Categories;
            app.file_sort_key = sort_key;
            app.file_sort_dir = SortDir::Asc;

            assert_eq!(app.visible_files().as_ref(), &expected, "{sort_key:?}");
        }
    }

    #[test]
    fn file_sort_keeps_low_signal_files_after_regular_files_in_both_directions() {
        for sort_key in [
            FileSortKey::Path,
            FileSortKey::Changes,
            FileSortKey::Category,
        ] {
            let mut app = test_app();
            let low_signal = DiffFile::from_patch(
                "a_imports.rs",
                "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
                "modified",
            );
            let regular = DiffFile::from_patch(
                "z_value.rs",
                "@@ -1,1 +1,2 @@\n context\n+let value = 1;",
                "modified",
            );
            app.diff_files = vec![low_signal, regular];
            app.file_sort_key = sort_key;

            for sort_dir in [SortDir::Asc, SortDir::Desc] {
                app.file_sort_dir = sort_dir;
                assert_eq!(
                    app.visible_files().as_ref(),
                    &vec![1, 0],
                    "{sort_key:?} {sort_dir:?} should keep low-signal files last"
                );
            }
        }
    }

    #[test]
    fn file_sort_recomputes_low_signal_priority_when_whitespace_filter_changes() {
        let mut app = test_app();
        let low_signal_after_filter = DiffFile::from_patch(
            "a_imports.rs",
            "@@ -1,2 +1,3 @@\n-    let old = 1;\n+  let old = 1;\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
            "modified",
        );
        let regular = DiffFile::from_patch(
            "z_value.rs",
            "@@ -1,1 +1,2 @@\n context\n+let value = 1;",
            "modified",
        );
        app.diff_files = vec![low_signal_after_filter, regular];
        app.file_sort_key = FileSortKey::Path;

        assert_eq!(app.visible_files().as_ref(), &vec![0, 1]);

        app.diff_ignore_whitespace = true;

        assert_eq!(app.visible_files().as_ref(), &vec![1, 0]);
    }

    #[test]
    fn deps_file_sort_keeps_mixed_test_group_in_normal_order_when_prioritizing_low_signal() {
        let mut app = test_app();
        let low_signal_impl = DiffFile::from_patch(
            "a_impl.rs",
            "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
            "modified",
        );
        let regular_test = DiffFile::from_patch(
            "a_impl_test.rs",
            "@@ -1,1 +1,2 @@\n context\n+assert_eq!(run(), 1);",
            "modified",
        );
        let low_signal_alone = DiffFile::from_patch(
            "z_imports.rs",
            "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
            "modified",
        );
        let regular = DiffFile::from_patch(
            "m_value.rs",
            "@@ -1,1 +1,2 @@\n context\n+let value = 1;",
            "modified",
        );
        app.diff_files = vec![low_signal_impl, regular_test, low_signal_alone, regular];
        app.file_sort_key = FileSortKey::Deps;
        app.file_list_view_mode = FileListViewMode::Flat;

        for sort_dir in [SortDir::Asc, SortDir::Desc] {
            app.file_sort_dir = sort_dir;
            let visible = app.visible_files();
            let impl_pos = visible.iter().position(|&i| i == 0).unwrap();
            let test_pos = visible.iter().position(|&i| i == 1).unwrap();
            let low_alone_pos = visible.iter().position(|&i| i == 2).unwrap();
            let regular_pos = visible.iter().position(|&i| i == 3).unwrap();
            let expected = if sort_dir == SortDir::Asc {
                vec![0, 1, 3, 2]
            } else {
                vec![3, 1, 0, 2]
            };

            assert_eq!(impl_pos.abs_diff(test_pos), 1);
            assert_eq!(
                visible.as_ref(),
                &expected,
                "mixed units stay in normal dependency order and pure low-signal units follow: {visible:?}"
            );
            assert!(regular_pos < low_alone_pos);
        }
    }

    #[test]
    fn category_file_sort_keeps_categories_contiguous_when_prioritizing_low_signal() {
        let mut app = test_app();
        let low_signal_impl = DiffFile::from_patch(
            "a_imports.rs",
            "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
            "modified",
        );
        let regular_impl = DiffFile::from_patch(
            "m_value.rs",
            "@@ -1,1 +1,2 @@\n context\n+let value = 1;",
            "modified",
        );
        let regular_test = DiffFile::from_patch(
            "z_handler_test.rs",
            "@@ -1,1 +1,2 @@\n context\n+assert_eq!(run(), 1);",
            "modified",
        );
        let other = DiffFile::from_status("README.md", "modified");
        app.diff_files = vec![low_signal_impl, regular_impl, regular_test, other];
        app.file_sort_key = FileSortKey::Deps;
        app.file_list_view_mode = FileListViewMode::Categories;

        assert_eq!(app.visible_files().as_ref(), &vec![1, 0, 2, 3]);
    }

    #[test]
    fn deps_file_sort_keeps_moved_partners_adjacent() {
        let mut app = test_app();
        // Indices: 0=zeta (alone), 1=a.rs (moved→b), 2=b.rs (moved←a), 3=mid.rs (alone)
        // Path-first encounter of the related pair is a.rs; pair should stay together
        // even though mid.rs sorts between a and b alphabetically.
        let zeta = DiffFile::from_status("zeta.rs", "modified");
        let a = DiffFile::from_patch(
            "a.rs",
            "@@ -1,5 +1,2 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
            "modified",
        );
        let b = DiffFile::from_patch(
            "b.rs",
            "@@ -1,2 +1,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
            "modified",
        );
        let mid = DiffFile::from_status("mid.rs", "modified");
        app.diff_files = vec![zeta, a, b, mid];
        app.moved_code = detect_moved_code(&app.diff_files, 3);
        app.file_sort_key = FileSortKey::Deps;

        let visible = app.visible_files();

        assert_eq!(
            visible.as_ref(),
            &vec![1, 2, 3, 0],
            "expected a.rs,b.rs adjacent then mid.rs,zeta.rs; got {visible:?}"
        );
    }

    /// Marking a file viewed bumps `file_version` and immediately re-sorts, so
    /// keying the import graph on that version would rebuild it — re-reading
    /// and re-parsing every changed file — on every `v`.
    #[test]
    fn import_graph_survives_marking_a_file_viewed() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
        ];

        let before = app.import_edges(&app.diff_files.clone());
        app.diff_files[0].viewed = true;
        app.versions.bump_files();
        let after = app.import_edges(&app.diff_files.clone());

        assert!(Rc::ptr_eq(&before, &after));
    }

    #[test]
    fn import_graph_is_rebuilt_when_the_file_set_changes() {
        let mut app = test_app();
        app.diff_files = vec![DiffFile::from_status("src/a.rs", "modified")];
        let before = app.import_edges(&app.diff_files.clone());

        app.diff_files
            .push(DiffFile::from_status("src/b.rs", "modified"));
        let after = app.import_edges(&app.diff_files.clone());

        assert!(!Rc::ptr_eq(&before, &after));
    }

    #[test]
    fn import_graph_is_rebuilt_when_diff_content_changes() {
        let mut app = test_app();
        app.diff_files = vec![DiffFile::from_patch(
            "src/app.rs",
            "@@ -1,1 +1,2 @@\n context\n+fn caller() {}\n",
            "modified",
        )];
        let before = app.import_edges(&app.diff_files.clone());

        app.diff_files[0] = DiffFile::from_patch(
            "src/app.rs",
            "@@ -1,1 +1,2 @@\n context\n+fn changed() {}\n",
            "modified",
        );
        let after = app.import_edges(&app.diff_files.clone());

        assert!(!Rc::ptr_eq(&before, &after));
    }

    #[test]
    fn deps_file_sort_orders_within_group_by_category_then_path() {
        let mut app = test_app();
        let impl_file = DiffFile::from_patch(
            "src/foo.rs",
            "@@ -1,5 +1,2 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
            "modified",
        );
        let test_file = DiffFile::from_patch(
            "src/foo_test.rs",
            "@@ -1,2 +1,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
            "modified",
        );
        let alone = DiffFile::from_status("alpha.rs", "modified");
        app.diff_files = vec![test_file, alone, impl_file];
        app.moved_code = detect_moved_code(&app.diff_files, 3);
        app.file_sort_key = FileSortKey::Deps;

        let visible = app.visible_files();

        // alone first; foo then its paired foo_test immediately after
        assert_eq!(visible.as_ref(), &vec![1, 2, 0]);
    }

    #[test]
    fn deps_file_sort_keeps_test_next_to_impl_despite_other_files() {
        let mut app = test_app();
        let helper = DiffFile::from_patch(
            "helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n",
            "modified",
        );
        let app_file = DiffFile::from_patch(
            "app.rs",
            "@@ -1,1 +1,2 @@\n context\n+use helper::run;\n",
            "modified",
        );
        let other = DiffFile::from_status("other.rs", "modified");
        let app_test = DiffFile::from_patch(
            "app_test.rs",
            "@@ -1,1 +1,2 @@\n context\n+use app::x;\n",
            "modified",
        );
        app.diff_files = vec![helper, app_file, other, app_test];
        app.moved_code = MovedCodeMap::empty();
        app.file_sort_key = FileSortKey::Deps;
        app.file_list_view_mode = FileListViewMode::Flat;

        let visible = app.visible_files();
        let app_pos = visible.iter().position(|&i| i == 1).unwrap();
        let test_pos = visible.iter().position(|&i| i == 3).unwrap();
        assert_eq!(
            test_pos,
            app_pos + 1,
            "app_test should follow app; got {visible:?}"
        );
    }

    #[test]
    fn deps_file_sort_keeps_mixed_import_group_in_dependency_order() {
        let mut app = test_app();
        // Alphabetically between app.rs and helper.rs — without import grouping it
        // would sit between them.
        let between = DiffFile::from_status("src/between.rs", "modified");
        let importer = DiffFile::from_patch(
            "src/app.rs",
            "@@ -1,1 +1,2 @@\n context\n+use crate::helper::run;\n",
            "modified",
        );
        let helper = DiffFile::from_patch(
            "src/helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n",
            "modified",
        );
        app.diff_files = vec![between, importer, helper];
        app.moved_code = MovedCodeMap::empty();
        app.file_sort_key = FileSortKey::Deps;

        let visible = app.visible_files();

        assert_eq!(
            visible.as_ref(),
            &vec![2, 1, 0],
            "a mixed dependency group should keep normal Deps order; got {visible:?}"
        );
    }

    #[test]
    fn deps_file_sort_puts_dependency_above_importer() {
        let mut app = test_app();
        // z_helper sorts after a_app alphabetically — topo must still put helper first.
        let importer = DiffFile::from_patch(
            "a_app.rs",
            "@@ -1,1 +1,2 @@\n context\n+use z_helper::run;\n",
            "modified",
        );
        let helper = DiffFile::from_patch(
            "z_helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n",
            "modified",
        );
        app.diff_files = vec![importer, helper];
        app.moved_code = MovedCodeMap::empty();
        app.file_sort_key = FileSortKey::Deps;

        let visible = app.visible_files();

        assert_eq!(
            visible.as_ref(),
            &vec![1, 0],
            "dependency z_helper must appear above importer a_app; got {visible:?}"
        );
    }

    #[test]
    fn deps_file_sort_keeps_mixed_group_at_earliest_member_path() {
        let mut app = test_app();
        // mid.rs sits between a_app and z_helper alphabetically. The related group
        // should appear at a_app's slot (not jump to z_helper's slot).
        let importer = DiffFile::from_patch(
            "a_app.rs",
            "@@ -1,1 +1,2 @@\n context\n+use z_helper::run;\n",
            "modified",
        );
        let mid = DiffFile::from_status("mid.rs", "modified");
        let helper = DiffFile::from_patch(
            "z_helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n",
            "modified",
        );
        app.diff_files = vec![importer, mid, helper];
        app.moved_code = MovedCodeMap::empty();
        app.file_sort_key = FileSortKey::Deps;

        let visible = app.visible_files();

        assert_eq!(
            visible.as_ref(),
            &vec![2, 0, 1],
            "a mixed dependency group should stay anchored at its earliest path; got {visible:?}"
        );
    }

    #[test]
    fn diff_filter_respects_custom_is_test_flag() {
        let mut app = test_app();
        let mut custom_test = DiffFile::from_status("qa/smoke.rs", "modified");
        custom_test.is_test = true;
        let mut negated_test = DiffFile::from_status("tests/helper.rs", "modified");
        negated_test.is_test = false;
        let builtin_test = DiffFile::from_status("tests/unit.rs", "modified");
        app.diff_files = vec![custom_test, negated_test, builtin_test];
        app.hide_viewed = false;

        app.diff_filter = DiffFilter::Tests;
        assert_eq!(app.visible_files().as_ref(), &vec![0, 2]);

        app.diff_filter = DiffFilter::Impl;
        assert_eq!(app.visible_files().as_ref(), &vec![1]);

        assert_eq!(
            app.review_file_categories().as_ref(),
            &vec![
                ReviewFileCategory::Tests,
                ReviewFileCategory::Implementation,
                ReviewFileCategory::Tests,
            ]
        );
    }
}
