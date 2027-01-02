use super::*;

type CachedAnnotationBundle = (Arc<AnnotatedDiff>, Arc<Vec<Option<String>>>);

impl App {
    fn annotation_key(&self, file_index: usize) -> AnnotatedDiffKey {
        AnnotatedDiffKey {
            file_index,
            file_version: self.versions.files(),
            comments_version: self.versions.comments(),
            ci_version: self.versions.ci(),
            ignore_whitespace: self.diff_ignore_whitespace,
            show_comments: self.show_line_comments,
            hide_resolved: self.hide_resolved_comments,
            review_mode: self.review.reviewing,
            adaptive_context: self.adaptive_context,
        }
    }

    pub fn get_cached_file_highlights(
        &self,
        file_index: usize,
    ) -> Option<std::sync::Arc<crate::app::FileHighlights>> {
        let key = self.annotation_key(file_index);
        self.cached_file_highlights.borrow_mut().get(&key).cloned()
    }

    pub fn set_cached_file_highlights(
        &self,
        file_index: usize,
        highlights: std::sync::Arc<crate::app::FileHighlights>,
    ) {
        let key = self.annotation_key(file_index);
        self.cached_file_highlights
            .borrow_mut()
            .insert(key, highlights);
    }

    pub fn get_cached_annotated_diff(
        &self,
        file_index: usize,
        ignore_whitespace: bool,
        show_comments: bool,
        hide_resolved: bool,
        review_mode: bool,
        adaptive_context: bool,
    ) -> Option<Arc<AnnotatedDiff>> {
        let key = AnnotatedDiffKey {
            file_index,
            file_version: self.versions.files(),
            comments_version: self.versions.comments(),
            ci_version: self.versions.ci(),
            ignore_whitespace,
            show_comments,
            hide_resolved,
            review_mode,
            adaptive_context,
        };
        self.cached_annotated_diff.borrow_mut().get(&key).cloned()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_cached_annotated_diff(
        &self,
        file_index: usize,
        ignore_whitespace: bool,
        show_comments: bool,
        hide_resolved: bool,
        review_mode: bool,
        adaptive_context: bool,
        value: Arc<AnnotatedDiff>,
    ) {
        let key = AnnotatedDiffKey {
            file_index,
            file_version: self.versions.files(),
            comments_version: self.versions.comments(),
            ci_version: self.versions.ci(),
            ignore_whitespace,
            show_comments,
            hide_resolved,
            review_mode,
            adaptive_context,
        };
        self.cached_annotated_diff.borrow_mut().insert(key, value);
    }

    pub fn get_cached_breadcrumbs(&self, file_index: usize) -> Option<Arc<Vec<Option<String>>>> {
        let key = BreadcrumbKey {
            file_index,
            file_version: self.versions.files(),
        };
        self.cached_breadcrumbs.borrow_mut().get(&key).cloned()
    }

    /// Symbol → definition sites for the whole diff, built on first use.
    ///
    /// Cheap enough to build synchronously: it walks the diff text and never
    /// touches the worktree, tree-sitter, or the annotation cache.
    pub(crate) fn definition_index(&self) -> Arc<DefinitionIndex> {
        let key = DefinitionIndexKey {
            file_version: self.versions.files(),
            ignore_whitespace: self.diff_ignore_whitespace,
        };
        if let Some((cached_key, index)) = self.code_nav.definition_index.borrow().as_ref()
            && *cached_key == key
        {
            return Arc::clone(index);
        }

        let index = Arc::new(crate::definition::build_definition_index(
            self.diff_files(),
            key.ignore_whitespace,
        ));
        *self.code_nav.definition_index.borrow_mut() = Some((key, Arc::clone(&index)));
        index
    }

    pub fn get_or_compute_cached_annotation_bundle(
        &self,
        file_index: usize,
    ) -> Option<CachedAnnotationBundle> {
        let ignore_whitespace = self.diff_ignore_whitespace;
        let show_comments = self.show_line_comments;
        let hide_resolved = self.hide_resolved_comments;
        let review_mode = self.review.reviewing;
        let adaptive_context = self.adaptive_context;

        let (cached_annotated, cached_breadcrumbs) = match (
            self.get_cached_annotated_diff(
                file_index,
                ignore_whitespace,
                show_comments,
                hide_resolved,
                review_mode,
                adaptive_context,
            ),
            self.get_cached_breadcrumbs(file_index),
        ) {
            (Some(annotated), Some(breadcrumbs)) => return Some((annotated, breadcrumbs)),
            cached => cached,
        };

        let file = self.diff_files().get(file_index)?;
        let hunks = crate::pipeline::preprocess::preprocess_hunks(&file.hunks, ignore_whitespace);
        if let Some(annotated) = cached_annotated {
            let breadcrumbs = Arc::new(
                crate::pipeline::default_pipeline::run_annotation_breadcrumbs(
                    &hunks,
                    &file.path,
                    self.worktree_path.as_deref(),
                    &self.pipeline_context,
                )
                .ok()?,
            );
            self.cached_breadcrumbs.borrow_mut().insert(
                BreadcrumbKey {
                    file_index,
                    file_version: self.versions.files(),
                },
                Arc::clone(&breadcrumbs),
            );
            return Some((annotated, breadcrumbs));
        }
        let threads = if show_comments {
            self.diff_comments
                .get(&file.path)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        } else {
            &[]
        };
        let pending: Vec<PendingReviewComment> = if review_mode {
            self.review
                .pending_comments
                .iter()
                .filter(|comment| comment.path == file.path)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        let (computed_annotated, computed_breadcrumbs) =
            crate::pipeline::default_pipeline::run_default_annotation_pipeline_borrowed(
                crate::pipeline::default_pipeline::AnnotationInput {
                    hunks: &hunks,
                    moved_code: self.moved_code().for_whitespace_mode(ignore_whitespace),
                    pr_substitutions: &self.pr_substitutions(),
                    file_index,
                    threads,
                    pending: &pending,
                    file_path: &file.path,
                    is_test_file: file.is_test,
                    hide_resolved,
                    ci_map: &self.ci_annotation_map,
                    adaptive_context,
                    worktree_path: if cached_breadcrumbs.is_some() {
                        None
                    } else {
                        self.worktree_path.as_deref()
                    },
                },
                &self.pipeline_context,
            )
            .ok()?;

        let annotated = cached_annotated.unwrap_or_else(|| {
            let annotated = Arc::new(computed_annotated);
            self.set_cached_annotated_diff(
                file_index,
                ignore_whitespace,
                show_comments,
                hide_resolved,
                review_mode,
                adaptive_context,
                Arc::clone(&annotated),
            );
            annotated
        });

        let breadcrumbs = cached_breadcrumbs.unwrap_or_else(|| {
            let key = BreadcrumbKey {
                file_index,
                file_version: self.versions.files(),
            };
            let breadcrumbs = Arc::new(computed_breadcrumbs);
            self.cached_breadcrumbs
                .borrow_mut()
                .insert(key, Arc::clone(&breadcrumbs));
            breadcrumbs
        });

        Some((annotated, breadcrumbs))
    }

    pub fn get_cached_unified_total(
        &self,
        file_index: usize,
        hide_resolved: bool,
        show_comments: bool,
        ignore_whitespace: bool,
        wrap_width: usize,
        code_wrap_width: Option<usize>,
    ) -> Option<usize> {
        let key = UnifiedTotalKey {
            file_index,
            file_version: self.versions.files(),
            comments_version: self.versions.comments(),
            hide_resolved,
            show_comments,
            ignore_whitespace,
            lockfile_raw_mode: self.lockfile_raw_mode,
            wrap_width,
            code_wrap_width,
        };
        self.cached_unified_total.borrow_mut().get(&key).copied()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_cached_unified_total(
        &self,
        file_index: usize,
        hide_resolved: bool,
        show_comments: bool,
        ignore_whitespace: bool,
        wrap_width: usize,
        code_wrap_width: Option<usize>,
        total: usize,
    ) {
        let key = UnifiedTotalKey {
            file_index,
            file_version: self.versions.files(),
            comments_version: self.versions.comments(),
            hide_resolved,
            show_comments,
            ignore_whitespace,
            lockfile_raw_mode: self.lockfile_raw_mode,
            wrap_width,
            code_wrap_width,
        };
        self.cached_unified_total.borrow_mut().insert(key, total);
    }

    pub fn get_cached_file_list_counts(
        &self,
        ignore_whitespace: bool,
    ) -> Option<Arc<Vec<(usize, usize)>>> {
        let key = FileListCountsKey {
            file_version: self.versions.files(),
            ignore_whitespace,
        };
        self.cached_file_list_counts.borrow_mut().get(&key).cloned()
    }

    pub fn set_cached_file_list_counts(
        &self,
        ignore_whitespace: bool,
        counts: Arc<Vec<(usize, usize)>>,
    ) {
        let key = FileListCountsKey {
            file_version: self.versions.files(),
            ignore_whitespace,
        };
        self.cached_file_list_counts
            .borrow_mut()
            .insert(key, counts);
    }

    pub fn get_cached_has_whitespace_hunks(&self) -> Option<Arc<Vec<bool>>> {
        let cache = self.cached_has_whitespace_hunks.borrow();
        cache
            .as_ref()
            .filter(|(version, _)| *version == self.versions.files())
            .map(|(_, values)| Arc::clone(values))
    }

    pub fn set_cached_has_whitespace_hunks(&self, values: Arc<Vec<bool>>) {
        *self.cached_has_whitespace_hunks.borrow_mut() = Some((self.versions.files(), values));
    }

    /// Renames that hold across the whole diff, for the current whitespace mode.
    pub fn pr_substitutions(&self) -> Arc<crate::pipeline::substitution::PrSubstitutions> {
        let key = FileSignalKey {
            file_version: self.versions.files(),
            ignore_whitespace: self.diff_ignore_whitespace,
        };
        if let Some(cached) = &*self.cached_pr_substitutions.borrow()
            && cached.key == key
        {
            return Arc::clone(&cached.value);
        }
        let files = self.diff_files();
        let content_fingerprint = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            super::getters_visibility::import_graph_fingerprint(files).hash(&mut hasher);
            for file in files {
                (file.generated, file.truncated).hash(&mut hasher);
            }
            hasher.finish()
        };
        let mut cache = self.cached_pr_substitutions.borrow_mut();
        if let Some(cached) = cache.as_mut()
            && cached.key.ignore_whitespace == key.ignore_whitespace
            && cached.content_fingerprint == content_fingerprint
        {
            cached.key = key;
            return Arc::clone(&cached.value);
        }
        let value = Arc::new(crate::pipeline::substitution::detect_pr_substitutions(
            files,
            self.diff_ignore_whitespace,
        ));
        *cache = Some(PrSubstitutionsCache {
            key,
            content_fingerprint,
            value: Arc::clone(&value),
        });
        value
    }

    /// Structural PR change map for the Conversation overview, cached per diff and whitespace mode.
    pub(crate) fn review_overview(&self) -> Arc<crate::review_overview::ReviewOverview> {
        let key = FileSignalKey {
            file_version: self.versions.files(),
            ignore_whitespace: self.diff_ignore_whitespace,
        };
        let edges = self.cached_import_edges();
        if let Some(cached) = &*self.cached_review_overview.borrow()
            && cached.key == key
            && Rc::ptr_eq(&cached.edges, &edges)
        {
            return Arc::clone(&cached.value);
        }
        let files = self.diff_files();
        let content_fingerprint = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            super::getters_visibility::import_graph_fingerprint(files).hash(&mut hasher);
            for file in files {
                (file.generated, file.truncated, file.is_test).hash(&mut hasher);
            }
            hasher.finish()
        };
        let mut cache = self.cached_review_overview.borrow_mut();
        if let Some(cached) = cache.as_mut()
            && cached.key.ignore_whitespace == key.ignore_whitespace
            && cached.content_fingerprint == content_fingerprint
            && Rc::ptr_eq(&cached.edges, &edges)
        {
            cached.key = key;
            return Arc::clone(&cached.value);
        }
        let subs = self.pr_substitutions();
        let value = Arc::new(crate::review_overview::build_review_overview(
            files,
            self.moved_code(),
            &subs,
            &edges,
            self.diff_ignore_whitespace,
        ));
        *cache = Some(ReviewOverviewCache {
            key,
            content_fingerprint,
            edges,
            value: Arc::clone(&value),
        });
        value
    }

    /// Compact control-flow path enclosing the current diff cursor line
    /// (e.g. `if ready › match event`), parsed once per file via tree-sitter.
    pub(crate) fn cursor_control_context(&self) -> Option<String> {
        if self.diff_focus != DiffFocus::DiffContent
            || self.pr_panel_view != PrPanelView::None
            || self.markdown_preview_open
        {
            return None;
        }
        let CommentTarget::Line { line, side, .. } = self.resolve_comment_target()? else {
            return None;
        };
        if side != "RIGHT" || line == 0 {
            return None;
        }
        let file_index = self.diff_file_index;
        let file = self.diff_files().get(file_index)?;
        let source_root = self.related_source_root()?;

        {
            let cache = self.cached_control_context.borrow();
            if let Some(ref cached) = *cache
                && cached.file_version == self.versions.files()
                && cached.file_index == file_index
                && cached.source_root.as_ref() == Some(&source_root)
                && cached.path == file.path
            {
                return cached.by_line.get(&line).cloned();
            }
        }

        let mut by_line = HashMap::new();
        if let Some(analyzer) = self.pipeline_context.source_analyzer()
            && let Some(source) = crate::local::read_file_content(&source_root, &file.path)
        {
            let mut unique_rows: Vec<usize> = Vec::new();
            let mut seen_rows: HashSet<u64> = HashSet::new();
            for item in walk_diff(&file.hunks) {
                if matches!(
                    item.kind,
                    DiffWalkKind::Line(DiffLine::Added(_) | DiffLine::Context(_))
                ) && item.new_line > 0
                    && seen_rows.insert(item.new_line)
                {
                    unique_rows.push(item.new_line as usize);
                    if unique_rows.len() >= 2_000 {
                        break;
                    }
                }
            }
            if !unique_rows.is_empty() {
                let contexts = analyzer.control_context(&file.path, &source, &unique_rows);
                for (row, headers) in unique_rows.into_iter().zip(contexts) {
                    if !headers.is_empty() {
                        by_line.insert(row as u64, headers.join(" › "));
                    }
                }
            }
        }

        let result = by_line.get(&line).cloned();
        *self.cached_control_context.borrow_mut() = Some(ControlContextCache {
            file_version: self.versions.files(),
            file_index,
            source_root: Some(source_root),
            path: file.path.clone(),
            by_line,
        });
        result
    }

    /// Why each changed line of a file may be skipped, cached per diff and
    /// whitespace mode. Moved-code results arrive with a `file_version` bump.
    pub fn file_signal(&self, file_index: usize) -> crate::pipeline::density::FileSignal {
        let key = FileSignalKey {
            file_version: self.versions.files(),
            ignore_whitespace: self.diff_ignore_whitespace,
        };
        if let Some(signal) = self
            .cached_file_signal
            .borrow_mut()
            .get(&key)
            .and_then(|values| values.get(file_index).copied().flatten())
        {
            return signal;
        }
        let signal = self
            .diff_files()
            .get(file_index)
            .map_or_else(Default::default, |file| {
                crate::pipeline::density::file_signal(
                    file,
                    file_index,
                    self.moved_code(),
                    &self.pr_substitutions(),
                    self.diff_ignore_whitespace,
                )
            });
        let mut cache = self.cached_file_signal.borrow_mut();
        if let Some(values) = cache.get_mut(&key) {
            let values = Arc::make_mut(values);
            if values.len() <= file_index {
                values.resize(file_index + 1, None);
            }
            values[file_index] = Some(signal);
        } else {
            let mut values = vec![None; file_index + 1];
            values[file_index] = Some(signal);
            cache.insert(key, Arc::new(values));
        }
        signal
    }

    pub fn cached_sbs_total(&self) -> Option<usize> {
        self.cached_sbs_total_for_width(self.current_review_diff_panel_width())
    }

    pub fn cached_sbs_total_for_width(&self, panel_width: u16) -> Option<usize> {
        let key = SideBySideTotalKey {
            annotation: self.annotation_key(self.diff_file_index),
            panel_width,
            wrap_lines: self.diff_wrap_lines,
            ribbon_mode: self.side_ribbon_mode,
            lockfile_raw_mode: self.lockfile_raw_mode,
        };
        self.cached_sbs_total.borrow_mut().get(&key).copied()
    }

    #[cfg(test)]
    pub fn set_cached_sbs_total(&self, total: usize) {
        self.set_cached_sbs_total_for_width(self.current_review_diff_panel_width(), total);
    }

    pub fn set_cached_sbs_total_for_width(&self, panel_width: u16, total: usize) {
        let key = SideBySideTotalKey {
            annotation: self.annotation_key(self.diff_file_index),
            panel_width,
            wrap_lines: self.diff_wrap_lines,
            ribbon_mode: self.side_ribbon_mode,
            lockfile_raw_mode: self.lockfile_raw_mode,
        };
        self.cached_sbs_total.borrow_mut().insert(key, total);
    }

    pub(crate) fn measured_markdown_block_lines(
        &self,
        text: &str,
        content_width: usize,
    ) -> Option<usize> {
        let key = (hash_str(text), text.len(), content_width);
        self.cached_markdown_block_lines
            .borrow_mut()
            .get(&key)
            .copied()
    }

    pub(crate) fn last_measured_markdown_block_lines(&self, text: &str) -> Option<usize> {
        let key = (hash_str(text), text.len());
        self.cached_markdown_block_last_lines
            .borrow_mut()
            .get(&key)
            .copied()
    }

    pub(crate) fn record_markdown_block_lines(
        &self,
        text: &str,
        content_width: usize,
        lines: usize,
    ) {
        let text_hash = hash_str(text);
        self.cached_markdown_block_lines
            .borrow_mut()
            .insert((text_hash, text.len(), content_width), lines);
        self.cached_markdown_block_last_lines
            .borrow_mut()
            .insert((text_hash, text.len()), lines);
    }

    pub fn is_annotation_computing(&self, file_index: usize) -> bool {
        let key = self.annotation_key(file_index);
        self.annotation_computing.borrow().contains(&key)
    }

    pub fn is_annotation_computing_any(&self) -> bool {
        !self.annotation_computing.borrow().is_empty()
    }

    pub(crate) fn request_bg_annotation(&mut self, file_index: usize) {
        let key = self.annotation_key(file_index);
        if self.cached_annotated_diff.borrow_mut().get(&key).is_some() {
            return;
        }
        if self.annotation_computing.borrow().contains(&key) {
            return;
        }

        let files = self.diff_files();
        let Some(file) = files.get(file_index) else {
            return;
        };

        let hunks =
            crate::pipeline::preprocess::preprocess_hunks(&file.hunks, self.diff_ignore_whitespace)
                .into_owned();

        let threads: Vec<CommentThread> = if self.show_line_comments {
            self.diff_comments
                .get(&file.path)
                .cloned()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let pending: Vec<PendingReviewComment> = if self.review.reviewing {
            self.review
                .pending_comments
                .iter()
                .filter(|p| p.path == file.path)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        let breadcrumb_key = BreadcrumbKey {
            file_index,
            file_version: self.versions.files(),
        };
        let cached_breadcrumbs = self
            .cached_breadcrumbs
            .borrow()
            .peek(&breadcrumb_key)
            .cloned();
        let req = BgAnnotationRequest {
            pipeline_context: self.pipeline_context.clone(),
            key: key.clone(),
            breadcrumb_key,
            cached_breadcrumbs,
            hunks,
            moved_code: self
                .moved_code()
                .clone_for_file(file_index, self.diff_ignore_whitespace),
            pr_substitutions: self.pr_substitutions().as_ref().clone(),
            file_index,
            threads,
            pending,
            file_path: file.path.clone(),
            is_test_file: file.is_test,
            hide_resolved: self.hide_resolved_comments,
            ci_map: self
                .ci_annotation_map
                .get(&file.path)
                .map(|annotations| HashMap::from([(file.path.clone(), annotations.clone())]))
                .unwrap_or_default(),
            adaptive_context: self.adaptive_context,
            worktree_path: self.worktree_path.clone(),
        };

        self.annotation_computing.borrow_mut().insert(key);
        self.bg_annotation_queue.push(req);
    }

    pub(super) fn prime_review_annotations_for_active_panel(&mut self) {
        if self.pr_panel_view != PrPanelView::None {
            return;
        }

        self.request_bg_annotation(self.diff_file_index);
    }

    pub(super) fn drain_bg_annotation_queue(&mut self) -> Vec<BgAnnotationRequest> {
        std::mem::take(&mut self.bg_annotation_queue)
    }
}

impl BgAnnotationRequest {
    pub(super) fn compute(self) -> super::run_tasks::AnnotationResult {
        let (annotated, breadcrumbs) =
            crate::pipeline::default_pipeline::run_default_annotation_pipeline_borrowed(
                crate::pipeline::default_pipeline::AnnotationInput {
                    hunks: &self.hunks,
                    moved_code: &self.moved_code,
                    pr_substitutions: &self.pr_substitutions,
                    file_index: self.file_index,
                    threads: &self.threads,
                    pending: &self.pending,
                    file_path: &self.file_path,
                    is_test_file: self.is_test_file,
                    hide_resolved: self.hide_resolved,
                    ci_map: &self.ci_map,
                    adaptive_context: self.adaptive_context,
                    worktree_path: if self.cached_breadcrumbs.is_some() {
                        None
                    } else {
                        self.worktree_path.as_deref()
                    },
                },
                &self.pipeline_context,
            )?;
        Ok((
            self.key,
            Arc::new(annotated),
            self.breadcrumb_key,
            self.cached_breadcrumbs
                .unwrap_or_else(|| Arc::new(breadcrumbs)),
        ))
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

    /// Highlights are precomputed *per annotated line*, so they must be
    /// invalidated by every input that can change the annotated line sequence.
    /// Otherwise the renderer draws cached text against fresh line numbers.
    #[test]
    fn cached_file_highlights_track_every_annotation_input() {
        type Change = fn(&mut App);
        let dimensions: Vec<(&str, Change)> = vec![
            ("file_version", |app| app.versions.bump_files()),
            ("comments_version", |app| app.versions.bump_comments()),
            ("ci_version", |app| app.versions.bump_ci()),
            ("ignore_whitespace", |app| {
                app.diff_ignore_whitespace = !app.diff_ignore_whitespace
            }),
            ("show_comments", |app| {
                app.show_line_comments = !app.show_line_comments
            }),
            ("hide_resolved", |app| {
                app.hide_resolved_comments = !app.hide_resolved_comments
            }),
            ("review_mode", |app| {
                app.review.reviewing = !app.review.reviewing
            }),
            ("adaptive_context", |app| {
                app.adaptive_context = !app.adaptive_context
            }),
        ];

        for (name, mutate) in dimensions {
            let mut app = App::new_test(test_local_repo());
            let highlights: Arc<FileHighlights> = Arc::new(vec![Vec::new()]);
            app.set_cached_file_highlights(0, Arc::clone(&highlights));
            assert!(
                app.get_cached_file_highlights(0).is_some(),
                "{name}: highlights should be cached before the change"
            );

            mutate(&mut app);

            assert!(
                app.get_cached_file_highlights(0).is_none(),
                "{name}: stale highlights survived the change"
            );
        }
    }

    /// `diff_idx` is a position in the rendered line sequence, and whitespace
    /// filtering renumbers it. Marks must follow the lines they belong to
    /// rather than land on whatever now sits at the old index.
    #[test]
    fn moved_marks_follow_their_lines_when_whitespace_is_filtered() {
        let donor = DiffFile::from_patch(
            "a.rs",
            "@@ -1,5 +1,1 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
            "modified",
        );
        // A whitespace-only hunk precedes the moved block, so filtering it
        // shifts every later diff_idx.
        let receiver = DiffFile::from_patch(
            "b.rs",
            "@@ -1,2 +1,2 @@\n-  let value = 1;\n+    let value = 1;\n@@ -10,1 +10,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
            "modified",
        );

        let moved_contents = |ignore_whitespace: bool| -> Vec<String> {
            let mut app = App::new_test(test_local_repo());
            app.diff_files = vec![donor.clone(), receiver.clone()];
            app.moved_code = crate::moved::detect_moved_code(&app.diff_files, 3);
            app.diff_ignore_whitespace = ignore_whitespace;
            let (annotated, _) = app.get_or_compute_cached_annotation_bundle(1).unwrap();
            annotated
                .lines
                .iter()
                .filter(|line| line.is_moved)
                .map(|line| line.content.clone())
                .collect()
        };

        let baseline = moved_contents(false);
        assert!(
            !baseline.is_empty(),
            "fixture is wrong: no moved lines detected without whitespace filtering"
        );

        // The moved block is untouched by whitespace filtering, so filtering
        // must neither move the marks nor drop them.
        assert_eq!(moved_contents(true), baseline);
    }

    #[test]
    fn cached_unified_total_is_scoped_by_wrap_width() {
        let app = App::new_test(test_local_repo());

        app.set_cached_unified_total(0, false, true, false, 80, None, 12);
        app.set_cached_unified_total(0, false, true, false, 40, Some(39), 18);
        app.set_cached_unified_total(0, false, true, false, 80, Some(79), 24);

        assert_eq!(
            app.get_cached_unified_total(0, false, true, false, 80, None),
            Some(12)
        );
        assert_eq!(
            app.get_cached_unified_total(0, false, true, false, 40, Some(39)),
            Some(18)
        );
        assert_eq!(
            app.get_cached_unified_total(0, false, true, false, 80, Some(79)),
            Some(24)
        );
    }

    #[test]
    fn cached_unified_total_invalidated_by_file_version() {
        let mut app = App::new_test(test_local_repo());

        app.set_cached_unified_total(0, false, true, false, 80, None, 100);
        assert_eq!(
            app.get_cached_unified_total(0, false, true, false, 80, None),
            Some(100)
        );

        // Changing file_version invalidates the cached value.
        app.versions.bump_files();
        assert_eq!(
            app.get_cached_unified_total(0, false, true, false, 80, None),
            None
        );
    }

    #[test]
    fn cached_side_by_side_total_is_scoped_by_panel_width() {
        let app = App::new_test(test_local_repo());

        app.set_cached_sbs_total_for_width(120, 40);

        assert_eq!(app.cached_sbs_total_for_width(120), Some(40));
        assert_eq!(app.cached_sbs_total_for_width(80), None);
    }

    #[test]
    fn cached_side_by_side_total_is_invalidated_by_file_version() {
        let mut app = App::new_test(test_local_repo());

        app.set_cached_sbs_total_for_width(120, 40);
        app.versions.bump_files();

        assert_eq!(app.cached_sbs_total_for_width(120), None);
    }

    #[test]
    fn cached_file_list_counts_is_scoped_by_whitespace_flag() {
        let app = App::new_test(test_local_repo());
        let with_ws = Arc::new(vec![(3, 1)]);
        let without_ws = Arc::new(vec![(1, 0)]);

        app.set_cached_file_list_counts(false, Arc::clone(&with_ws));
        app.set_cached_file_list_counts(true, Arc::clone(&without_ws));

        assert_eq!(app.get_cached_file_list_counts(false), Some(with_ws));
        assert_eq!(app.get_cached_file_list_counts(true), Some(without_ws));
    }

    #[test]
    fn cached_file_list_counts_invalidated_by_file_version() {
        let mut app = App::new_test(test_local_repo());
        let counts = Arc::new(vec![(2, 2)]);

        app.set_cached_file_list_counts(true, counts);
        assert!(app.get_cached_file_list_counts(true).is_some());

        app.versions.bump_files();

        assert!(app.get_cached_file_list_counts(true).is_none());
    }

    #[test]
    fn cached_has_whitespace_hunks_invalidated_by_file_version() {
        let mut app = App::new_test(test_local_repo());
        let values = Arc::new(vec![true, false]);

        app.set_cached_has_whitespace_hunks(Arc::clone(&values));
        let cached = app.get_cached_has_whitespace_hunks().unwrap();
        assert!(Arc::ptr_eq(&cached, &values));

        app.versions.bump_files();
        assert!(app.get_cached_has_whitespace_hunks().is_none());
    }

    #[test]
    fn pr_substitutions_survive_a_version_bump_that_leaves_the_diff_unchanged() {
        let mut app = App::new_test(test_local_repo());
        app.diff_files = vec![
            DiffFile::from_patch(
                "src/core.rs",
                "@@ -1,1 +1,1 @@\n-fn load_config() {\n+fn read_config() {",
                "modified",
            ),
            DiffFile::from_patch(
                "src/main.rs",
                "@@ -1,1 +1,1 @@\n-    load_config();\n+    read_config();",
                "modified",
            ),
        ];
        let first = app.pr_substitutions();
        assert!(!first.is_empty());

        app.diff_files[1].viewed = true;
        app.versions.bump_files();
        assert!(Arc::ptr_eq(&first, &app.pr_substitutions()));

        app.diff_files.pop();
        app.versions.bump_files();
        assert!(!Arc::ptr_eq(&first, &app.pr_substitutions()));
    }

    #[test]
    fn file_signal_is_scoped_by_whitespace_and_file_version() {
        let mut app = App::new_test(test_local_repo());
        app.diff_files = vec![DiffFile::from_patch(
            "src/imports.rs",
            "@@ -1,2 +1,2 @@\n-    let old = 1;\n+  let old = 1;\n-use old::Thing;\n+use new::Thing;",
            "modified",
        )];

        assert!(!app.file_signal(0).is_low_signal());
        app.diff_ignore_whitespace = true;
        assert!(app.file_signal(0).is_low_signal());

        app.diff_files = vec![DiffFile::from_patch(
            "src/value.rs",
            "@@ -1,1 +1,1 @@\n-let value = 1;\n+let value = 2;",
            "modified",
        )];
        assert!(
            app.file_signal(0).is_low_signal(),
            "cached until the diff version changes"
        );
        app.versions.bump_files();
        assert!(!app.file_signal(0).is_low_signal());
    }

    #[test]
    fn prime_review_annotations_for_active_panel_skips_conversation() {
        let mut app = App::new_test(test_local_repo());
        app.diff_files = vec![DiffFile::from_status("src/lib.rs", "modified")];
        app.pr_panel_view = PrPanelView::Conversation;

        app.prime_review_annotations_for_active_panel();

        assert!(app.bg_annotation_queue.is_empty());
    }

    #[test]
    fn prime_review_annotations_for_active_panel_queues_selected_file() {
        let mut app = App::new_test(test_local_repo());
        app.diff_files = vec![
            DiffFile::from_status("src/one.rs", "modified"),
            DiffFile::from_status("src/two.rs", "modified"),
        ];
        app.diff_file_index = 1;
        app.pr_panel_view = PrPanelView::None;

        app.prime_review_annotations_for_active_panel();

        assert_eq!(app.bg_annotation_queue.len(), 1);
        assert_eq!(app.bg_annotation_queue[0].file_index, 1);
        assert_eq!(app.bg_annotation_queue[0].file_path, "src/two.rs");
    }

    #[test]
    fn get_or_compute_cached_annotation_bundle_populates_caches() {
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            "fn sample() {\n    let after = 1;\n}\n",
        )
        .unwrap();

        let mut app = App::new_test(test_local_repo());
        app.worktree_path = Some(temp.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n-before\n+after\n",
            "modified",
        )];

        let first = app.get_or_compute_cached_annotation_bundle(0).unwrap();
        let second = app.get_or_compute_cached_annotation_bundle(0).unwrap();

        assert!(Arc::ptr_eq(&first.0, &second.0));
        assert!(Arc::ptr_eq(&first.1, &second.1));
        assert!(!first.0.lines.is_empty());
        assert_eq!(app.get_cached_breadcrumbs(0), Some(Arc::clone(&first.1)));
    }
    #[test]
    fn cached_annotation_matches_owned_pipeline_across_display_inputs() {
        let mut app = App::new_test(test_local_repo());
        app.diff_files = vec![DiffFile::from_patch(
            "sample.rs",
            "@@ -1,3 +1,3 @@\n fn sample() {\n-    let value = 1;\n+  let value = 1;\n }\n",
            "modified",
        )];
        app.review.pending_comments = ["other.rs", "sample.rs", "sample.rs"]
            .into_iter()
            .map(|path| PendingReviewComment {
                id: 0,
                path: path.into(),
                line: Some(2),
                side: "RIGHT".into(),
                body: path.into(),
                start_line: None,
                start_side: None,
                in_reply_to: None,
            })
            .collect();
        Arc::make_mut(&mut app.diff_comments).insert(
            "sample.rs".into(),
            [false, true]
                .into_iter()
                .map(|is_resolved| CommentThread {
                    node_id: format!("thread-{is_resolved}"),
                    path: "sample.rs".into(),
                    line: Some(2),
                    original_line: None,
                    side: "RIGHT".into(),
                    comments: Vec::new(),
                    is_resolved,
                    is_outdated: false,
                })
                .collect(),
        );
        app.ci_annotation_map.insert(
            "sample.rs".into(),
            vec![crate::pipeline::ci::CiAnnotation {
                path: "sample.rs".into(),
                start_line: 2,
                end_line: 2,
                level: crate::pipeline::ci::AnnotationLevel::Warning,
                message: "warning".into(),
                title: "title".into(),
                check_name: "check".into(),
            }],
        );
        for flags in 0..32 {
            app.diff_ignore_whitespace = flags & 1 != 0;
            app.adaptive_context = flags & 2 != 0;
            app.show_line_comments = flags & 4 != 0;
            app.review.reviewing = flags & 8 != 0;
            app.hide_resolved_comments = flags & 16 != 0;
            let file = &app.diff_files[0];
            let expected = crate::pipeline::default_pipeline::run_default_annotation_pipeline(
                crate::pipeline::model::AnnotationRequest {
                    hunks: crate::pipeline::preprocess::preprocess_hunks(
                        &file.hunks,
                        app.diff_ignore_whitespace,
                    )
                    .into_owned(),
                    pr_substitutions: app.pr_substitutions().as_ref().clone(),
                    moved_code: app
                        .moved_code()
                        .clone_for_whitespace_mode(app.diff_ignore_whitespace),
                    file_index: 0,
                    threads: if app.show_line_comments {
                        app.diff_comments[&file.path].clone()
                    } else {
                        Vec::new()
                    },
                    pending: if app.review.reviewing {
                        app.review
                            .pending_comments
                            .iter()
                            .filter(|p| p.path == file.path)
                            .cloned()
                            .collect()
                    } else {
                        Vec::new()
                    },
                    file_path: file.path.clone(),
                    is_test_file: file.is_test,
                    hide_resolved: app.hide_resolved_comments,
                    ci_map: app.ci_annotation_map.clone(),
                    adaptive_context: app.adaptive_context,
                    worktree_path: None,
                },
                &crate::pipeline::model::PipelineContext::default(),
            )
            .unwrap();
            let (actual, _) = app.get_or_compute_cached_annotation_bundle(0).unwrap();
            assert_eq!(
                format!("{:?}", actual.lines),
                format!("{:?}", expected.annotated.lines),
                "flags={flags}"
            );
            assert_eq!(actual.comment_map, expected.annotated.comment_map);
            assert_eq!(actual.pending_map, expected.annotated.pending_map);
            assert_eq!(
                format!("{:?}", actual.paired_blocks),
                format!("{:?}", expected.annotated.paired_blocks)
            );
            assert_eq!(
                format!("{:?}", actual.substitutions),
                format!("{:?}", expected.annotated.substitutions)
            );
        }
    }

    #[test]
    fn cached_breadcrumbs_survive_annotation_changes_and_refresh_with_file_version() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("sample.rs");
        std::fs::write(&source, "fn before() {\n let value = 1;\n}\n").unwrap();
        let mut app = App::new_test(test_local_repo());
        app.worktree_path = Some(temp.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "sample.rs",
            "@@ -2,1 +2,1 @@\n- let value = 0;\n+ let value = 1;\n",
            "modified",
        )];
        let first = app.get_or_compute_cached_annotation_bundle(0).unwrap();
        assert_eq!(&*first.1, &[Some("fn before".into())]);
        app.versions.bump_comments();
        app.versions.bump_ci();
        app.review.reviewing = true;
        app.adaptive_context = !app.adaptive_context;
        let changed = app.get_or_compute_cached_annotation_bundle(0).unwrap();
        assert!(!Arc::ptr_eq(&first.0, &changed.0));
        assert!(Arc::ptr_eq(&first.1, &changed.1));
        std::fs::write(&source, "fn after() {\n let value = 1;\n}\n").unwrap();
        app.versions.bump_files();
        let refreshed = app.get_or_compute_cached_annotation_bundle(0).unwrap();
        assert_eq!(&*refreshed.1, &[Some("fn after".into())]);
        assert!(!Arc::ptr_eq(&changed.1, &refreshed.1));
        std::fs::remove_file(source).unwrap();
        app.versions.bump_files();
        let missing = app.get_or_compute_cached_annotation_bundle(0).unwrap();
        assert!(missing.1.is_empty());
        app.versions.bump_comments();
        let empty_hit = app.get_or_compute_cached_annotation_bundle(0).unwrap();
        assert!(Arc::ptr_eq(&missing.1, &empty_hit.1));
    }
    #[test]
    fn bg_annotation_preserves_breadcrumb_snapshot_after_eviction() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            for empty in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                if !empty {
                    std::fs::write(
                        temp.path().join("sample.rs"),
                        "fn snapshot() {\n let value = 1;\n}\n",
                    )
                    .unwrap();
                }
                let mut app = App::new_test(test_local_repo());
                app.worktree_path = Some(temp.path().to_path_buf());
                app.diff_files = vec![DiffFile::from_patch(
                    "sample.rs",
                    "@@ -2,1 +2,1 @@\n- let value = 0;\n+ let value = 1;\n",
                    "modified",
                )];
                let (_, breadcrumbs) = app.get_or_compute_cached_annotation_bundle(0).unwrap();
                assert_eq!(breadcrumbs.is_empty(), empty);
                app.versions.bump_comments();
                app.request_bg_annotation(0);
                let req = app.drain_bg_annotation_queue().pop().unwrap();
                let key = req.key.clone();
                let bc_key = req.breadcrumb_key.clone();
                app.cached_breadcrumbs.borrow_mut().remove(&bc_key);
                std::fs::write(
                    temp.path().join("sample.rs"),
                    "fn changed() {\n let value = 1;\n}\n",
                )
                .unwrap();
                let handle = tokio::task::spawn_blocking(move || req.compute());
                while !handle.is_finished() {
                    tokio::task::yield_now().await;
                }
                let mut tasks = crate::app::run_tasks::BgTasks::default();
                tasks.annotations.push((handle, key.clone()));
                assert!(app.drain_annotation_tasks(&mut tasks).await);
                let actual = app.get_cached_breadcrumbs(0).unwrap();
                assert!(Arc::ptr_eq(&breadcrumbs, &actual));
                assert!(!app.annotation_computing.borrow().contains(&key));
            }
        });
    }
    #[test]
    fn bg_annotation_preserves_cache_keys_lru_and_intervening_results() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            for change in ["breadcrumb", "annotation", "version"] {
                let mut app = App::new_test(test_local_repo());
                app.diff_files = vec![DiffFile::from_patch(
                    "sample.rs",
                    "@@ -1,1 +1,1 @@\n-before\n+after\n",
                    "modified",
                )];
                let (_, breadcrumb) = app.get_or_compute_cached_annotation_bundle(0).unwrap();
                app.versions.bump_comments();
                let bc_key = BreadcrumbKey {
                    file_index: 0,
                    file_version: app.versions.files(),
                };
                app.cached_breadcrumbs.borrow_mut().insert(
                    BreadcrumbKey {
                        file_index: 1,
                        file_version: app.versions.files(),
                    },
                    Arc::new(Vec::new()),
                );
                let order = app.cached_breadcrumbs.borrow().order().clone();
                app.request_bg_annotation(0);
                assert!(app.cached_breadcrumbs.borrow().order() == &order);
                let req = app.drain_bg_annotation_queue().pop().unwrap();
                let key = req.key.clone();
                let replacement = Arc::new(vec![Some("intervening".into())]);
                let annotated = app.get_or_compute_cached_annotation_bundle(0).unwrap().0;
                if change == "breadcrumb" {
                    app.cached_breadcrumbs
                        .borrow_mut()
                        .insert(bc_key.clone(), Arc::clone(&replacement));
                }
                if change == "version" {
                    app.versions.bump_files();
                }
                let handle = tokio::task::spawn_blocking(move || req.compute());
                while !handle.is_finished() {
                    tokio::task::yield_now().await;
                }
                let mut tasks = crate::app::run_tasks::BgTasks::default();
                tasks.annotations.push((handle, key.clone()));
                app.drain_annotation_tasks(&mut tasks).await;
                assert!(Arc::ptr_eq(
                    app.cached_annotated_diff.borrow().peek(&key).unwrap(),
                    &annotated
                ));
                let expected = if change == "breadcrumb" {
                    &replacement
                } else {
                    &breadcrumb
                };
                assert!(Arc::ptr_eq(
                    app.cached_breadcrumbs.borrow().peek(&bc_key).unwrap(),
                    expected
                ));
                if change == "version" {
                    assert!(app.get_cached_breadcrumbs(0).is_none());
                }
            }
        });
    }
    #[test]
    fn breadcrumb_only_miss_keeps_annotation_arc_for_source_and_whitespace_modes() {
        for ignore_whitespace in [false, true] {
            for source_mode in ["present", "absent", "missing"] {
                let temp = tempfile::tempdir().unwrap();
                let path = temp.path().join("sample.rs");
                std::fs::write(&path, "fn before() {\n let value = 1;\n}\n").unwrap();
                let mut app = App::new_test(test_local_repo());
                app.worktree_path = Some(temp.path().to_path_buf());
                app.diff_ignore_whitespace = ignore_whitespace;
                app.diff_files = vec![DiffFile::from_patch(
                    "sample.rs",
                    "@@ -2,1 +2,1 @@\n- let value = 0;\n+ let value = 1;\n",
                    "modified",
                )];
                let first = app.get_or_compute_cached_annotation_bundle(0).unwrap();
                let key = BreadcrumbKey {
                    file_index: 0,
                    file_version: app.versions.files(),
                };
                app.cached_breadcrumbs.borrow_mut().remove(&key);
                std::fs::write(&path, "fn after() {\n let value = 1;\n}\n").unwrap();
                if source_mode == "absent" {
                    app.worktree_path = None;
                }
                if source_mode == "missing" {
                    std::fs::remove_file(&path).unwrap();
                }
                let (annotated, breadcrumbs) =
                    app.get_or_compute_cached_annotation_bundle(0).unwrap();
                assert!(Arc::ptr_eq(&first.0, &annotated));
                if source_mode == "present" {
                    assert_eq!(&*breadcrumbs, &[Some("fn after".into())]);
                } else {
                    assert!(breadcrumbs.is_empty());
                }
            }
        }
    }
    #[test]
    fn background_annotation_scopes_moved_and_ci_to_the_requested_file() {
        use crate::pipeline::ci::{AnnotationLevel, CiAnnotation};
        for ignore_whitespace in [false, true] {
            for target_ci in [false, true] {
                let mut app = App::new_test(test_local_repo());
                app.diff_files = vec![
                    DiffFile::from_patch(
                        "a.rs",
                        "@@ -1,4 +1,0 @@\n-fn moved() {\n- call_first();\n- call_second();\n-}\n",
                        "modified",
                    ),
                    DiffFile::from_patch(
                        "b.rs",
                        "@@ -1,1 +1,1 @@\n- let value = 1;\n+  let value = 1;\n@@ -10,1 +10,5 @@\n context\n+fn moved() {\n+ call_first();\n+ call_second();\n+}\n",
                        "modified",
                    ),
                ];
                app.moved_code = crate::moved::detect_moved_code(&app.diff_files, 3);
                app.diff_ignore_whitespace = ignore_whitespace;
                for path in ["a.rs", "b.rs"] {
                    if path == "a.rs" || target_ci {
                        app.ci_annotation_map.insert(
                            path.into(),
                            vec![CiAnnotation {
                                path: path.into(),
                                start_line: 11,
                                end_line: 12,
                                level: AnnotationLevel::Warning,
                                message: path.into(),
                                title: "title".into(),
                                check_name: "check".into(),
                            }],
                        );
                    }
                }
                let file = &app.diff_files[1];
                let expected = crate::pipeline::default_pipeline::run_default_annotation_pipeline(
                    crate::pipeline::model::AnnotationRequest {
                        hunks: crate::pipeline::preprocess::preprocess_hunks(
                            &file.hunks,
                            ignore_whitespace,
                        )
                        .into_owned(),
                        pr_substitutions: app.pr_substitutions().as_ref().clone(),
                        moved_code: app
                            .moved_code()
                            .clone_for_whitespace_mode(ignore_whitespace),
                        file_index: 1,
                        threads: Vec::new(),
                        pending: Vec::new(),
                        file_path: file.path.clone(),
                        is_test_file: file.is_test,
                        hide_resolved: app.hide_resolved_comments,
                        ci_map: app.ci_annotation_map.clone(),
                        adaptive_context: app.adaptive_context,
                        worktree_path: None,
                    },
                    &crate::pipeline::model::PipelineContext::default(),
                )
                .unwrap();
                assert!(expected.annotated.lines.iter().any(|line| line.is_moved));
                app.request_bg_annotation(1);
                let req = app.drain_bg_annotation_queue().pop().unwrap();
                assert_eq!(req.ci_map.len(), usize::from(target_ci));
                assert_eq!(
                    format!("{:?}", req.ci_map.get("b.rs")),
                    format!("{:?}", app.ci_annotation_map.get("b.rs"))
                );
                for wi in walk_diff(&app.diff_files[0].hunks) {
                    assert!(!req.moved_code.is_moved(0, wi.diff_idx));
                }
                let (_, actual, _, _) = req.compute().unwrap();
                assert_eq!(
                    format!("{:?}", actual.lines),
                    format!("{:?}", expected.annotated.lines)
                );
                assert_eq!(actual.comment_map, expected.annotated.comment_map);
                assert_eq!(actual.pending_map, expected.annotated.pending_map);
            }
        }
    }
    #[test]
    fn bg_request_keeps_analyzer_alive_after_app_is_dropped() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Analyzer(Arc<AtomicUsize>);
        impl rui_core::source::SourceAnalyzer for Analyzer {
            fn scopes(
                &self,
                _: &str,
                _: &str,
                rows: &[usize],
            ) -> Vec<Option<rui_core::source::ScopePath>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                rows.iter()
                    .map(|_| {
                        Some(rui_core::source::ScopePath {
                            segments: vec![rui_core::source::ScopeSegment {
                                kind: "scope".into(),
                                name: "retained".into(),
                            }],
                        })
                    })
                    .collect()
            }
            fn imports(&self, _: &str, _: &str) -> Vec<String> {
                vec![]
            }
            fn resolve_imports(
                &self,
                _: &[&str],
                _: &[rui_core::source::FileImports],
            ) -> Vec<(usize, usize)> {
                vec![]
            }
        }
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("sample.any"), "source").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let analyzer = Arc::new(Analyzer(Arc::clone(&calls)));
        let weak = Arc::downgrade(&analyzer);
        let mut app = App::new_test(test_local_repo());
        app.pipeline_context =
            crate::pipeline::model::PipelineContext::with_source_analyzer(analyzer.clone());
        app.worktree_path = Some(temp.path().to_path_buf());
        app.diff_files = vec![DiffFile::from_patch(
            "sample.any",
            "@@ -1 +1 @@\n-source\n+source",
            "modified",
        )];
        drop(analyzer);
        app.request_bg_annotation(0);
        let req = app.drain_bg_annotation_queue().pop().unwrap();
        drop(app);
        assert!(weak.upgrade().is_some());
        let result = std::thread::spawn(move || req.compute())
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(&*result.3, &[Some("scope retained".into())]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(weak.upgrade().is_none());
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        #[derive(Clone, Debug)]
        enum CacheStep {
            BumpFileVersion,
            BumpCommentsVersion,
            BumpCiVersion,
            ToggleWhitespace,
            ToggleShowComments,
            ToggleHideResolved,
            ToggleReviewMode,
            ToggleAdaptiveContext,
            ReadOrPopulate,
        }

        fn cache_step_strategy() -> impl Strategy<Value = CacheStep> {
            prop_oneof![
                Just(CacheStep::BumpFileVersion),
                Just(CacheStep::BumpCommentsVersion),
                Just(CacheStep::BumpCiVersion),
                Just(CacheStep::ToggleWhitespace),
                Just(CacheStep::ToggleShowComments),
                Just(CacheStep::ToggleHideResolved),
                Just(CacheStep::ToggleReviewMode),
                Just(CacheStep::ToggleAdaptiveContext),
                Just(CacheStep::ReadOrPopulate),
            ]
        }

        fn state_tag(app: &App) -> usize {
            (app.versions.files() * 1_000_000)
                + (app.versions.comments() * 10_000)
                + (app.versions.ci() * 100)
                + (usize::from(app.diff_ignore_whitespace) << 4)
                + (usize::from(app.show_line_comments) << 3)
                + (usize::from(app.hide_resolved_comments) << 2)
                + (usize::from(app.review.reviewing) << 1)
                + usize::from(app.adaptive_context)
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(48))]

            #[test]
            fn annotated_diff_cache_never_returns_stale_entry_across_version_and_flag_mutations(
                steps in prop::collection::vec(cache_step_strategy(), 1..40),
            ) {
                let mut app = App::new_test(test_local_repo());
                for step in steps {
                    match step {
                        CacheStep::BumpFileVersion => app.versions.bump_files(),
                        CacheStep::BumpCommentsVersion => app.versions.bump_comments(),
                        CacheStep::BumpCiVersion => app.versions.bump_ci(),
                        CacheStep::ToggleWhitespace => {
                            app.diff_ignore_whitespace = !app.diff_ignore_whitespace;
                        }
                        CacheStep::ToggleShowComments => {
                            app.show_line_comments = !app.show_line_comments;
                        }
                        CacheStep::ToggleHideResolved => {
                            app.hide_resolved_comments = !app.hide_resolved_comments;
                        }
                        CacheStep::ToggleReviewMode => {
                            app.review.reviewing = !app.review.reviewing;
                        }
                        CacheStep::ToggleAdaptiveContext => {
                            app.adaptive_context = !app.adaptive_context;
                        }
                        CacheStep::ReadOrPopulate => {
                            let expected_tag = state_tag(&app);
                            if let Some(cached) = app.get_cached_annotated_diff(
                                0,
                                app.diff_ignore_whitespace,
                                app.show_line_comments,
                                app.hide_resolved_comments,
                                app.review.reviewing,
                                app.adaptive_context,
                            ) {
                                let expected = [expected_tag];
                                prop_assert_eq!(
                                    cached.comment_map.get(&0).map(Vec::as_slice),
                                    Some(expected.as_slice())
                                );
                            } else {
                                let fresh = Arc::new(AnnotatedDiff {
                                    lines: Vec::new(),
                                    paired_blocks: Vec::new(),
                                    comment_map: HashMap::from([(0, vec![expected_tag])]),
                                    pending_map: HashMap::new(),
                                    substitutions: Vec::new(),
                                });
                                app.set_cached_annotated_diff(
                                    0,
                                    app.diff_ignore_whitespace,
                                    app.show_line_comments,
                                    app.hide_resolved_comments,
                                    app.review.reviewing,
                                    app.adaptive_context,
                                    fresh,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
