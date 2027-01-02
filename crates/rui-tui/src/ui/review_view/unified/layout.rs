use super::*;

pub(super) enum UnifiedRow {
    LockSummaryHeader,
    LockSummaryUpdate(usize),
    LockSummaryAdded(usize),
    LockSummaryRemoved(usize),
    LockSummaryBlank,
    FileComment {
        thread_idx: usize,
        offset: usize,
    },
    FilePending {
        pending_idx: usize,
        offset: usize,
    },
    AdaptiveFold {
        line_idx: usize,
        hidden_count: usize,
    },
    DensityFold {
        line_idx: usize,
        hidden_count: usize,
    },
    Substitution {
        summary: String,
    },
    HunkSep,
    ClusterHeader {
        summary: String,
    },
    ExpandedContext {
        target: ContextExpandTarget,
        line_offset: usize,
        old_line: usize,
        new_line: usize,
        wrap_offset: usize,
    },
    HunkHeader {
        line_idx: usize,
        hunk_idx: usize,
    },
    IndentFold {
        block_count: usize,
    },
    MovedHeader {
        line_idx: usize,
    },
    DiffLine {
        line_idx: usize,
        wrap_offset: usize,
    },
    CiAnnotation {
        line_idx: usize,
        ann_idx: usize,
    },
    LineComment {
        thread_idx: usize,
        offset: usize,
    },
    LinePending {
        pending_idx: usize,
        offset: usize,
    },
    Truncated,
}

#[derive(Clone)]
pub(super) struct CachedUnifiedLayout {
    pub(super) rows: Arc<Vec<UnifiedRow>>,
    pub(super) maps: DiffCursorMaps,
    pub(super) hunk_review_hints: Arc<Vec<Option<&'static str>>>,
    /// Sorted `(row_idx, line_idx, hunk_idx)` entries for O(log H) sticky header lookup.
    pub(super) hunk_header_rows: Arc<Vec<(usize, usize, usize)>>,
    pub(super) overview_markers: Arc<Vec<(usize, crate::ui::scrollbar::OverviewMark)>>,
}

pub(super) struct UnifiedLayoutCacheEntry {
    pub(super) annotated: Arc<AnnotatedDiff>,
    pub(super) hunk_breadcrumbs: Arc<Vec<Option<String>>>,
    pub(super) file_index: usize,
    pub(super) comment_wrap_width: usize,
    pub(super) code_wrap_width: Option<usize>,
    pub(super) density_mode: DensityMode,
    pub(super) diff_ignore_whitespace: bool,
    pub(super) truncated: bool,
    pub(super) lock_summary_lines: usize,
    pub(super) lockfile_raw_mode: bool,
    pub(super) threads_len: usize,
    pub(super) pending_len: usize,
    pub(super) folds_fingerprint: u64,
    pub(super) layout: CachedUnifiedLayout,
}

thread_local! {
    pub(super) static UNIFIED_LAYOUT_CACHE: RefCell<Option<UnifiedLayoutCacheEntry>> = const { RefCell::new(None) };
}

pub(super) fn unified_folds_fingerprint(
    file_index: usize,
    expanded_ranges: &HashMap<(usize, ContextExpandTarget), Vec<String>>,
    adaptive_fold_expanded: &HashSet<(usize, usize)>,
    indent_fold_expanded: &HashSet<(usize, usize)>,
    density_fold_expanded: &HashSet<(usize, usize)>,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();

    let mut exp: Vec<(ContextExpandTarget, usize)> = expanded_ranges
        .iter()
        .filter(|((fi, _), _)| *fi == file_index)
        .map(|((_, target), lines)| (*target, lines.len()))
        .collect();
    exp.sort_unstable();
    exp.hash(&mut hasher);

    let mut adaptive: Vec<usize> = adaptive_fold_expanded
        .iter()
        .filter(|(fi, _)| *fi == file_index)
        .map(|(_, start)| *start)
        .collect();
    adaptive.sort_unstable();
    adaptive.hash(&mut hasher);

    let mut indent: Vec<usize> = indent_fold_expanded
        .iter()
        .filter(|(fi, _)| *fi == file_index)
        .map(|(_, start)| *start)
        .collect();
    indent.sort_unstable();
    indent.hash(&mut hasher);

    let mut density: Vec<usize> = density_fold_expanded
        .iter()
        .filter(|(fi, _)| *fi == file_index)
        .map(|(_, start)| *start)
        .collect();
    density.sort_unstable();
    density.hash(&mut hasher);

    hasher.finish()
}

pub(super) fn cached_unified_layout(
    view: &UnifiedView<'_>,
    folds_fingerprint: u64,
) -> Option<CachedUnifiedLayout> {
    let file = &view.files[view.file_index];
    UNIFIED_LAYOUT_CACHE.with(|cell| {
        let borrow = cell.borrow();
        let entry = borrow.as_ref()?;
        if Arc::ptr_eq(&entry.annotated, &view.annotated)
            && Arc::ptr_eq(&entry.hunk_breadcrumbs, &view.hunk_breadcrumbs)
            && entry.file_index == view.file_index
            && entry.comment_wrap_width == view.comment_wrap_width
            && entry.code_wrap_width == view.code_wrap_width
            && entry.density_mode == view.density_mode
            && entry.diff_ignore_whitespace == view.diff_ignore_whitespace
            && entry.truncated == file.truncated
            && entry.lock_summary_lines == view.lock_summary_lines
            && entry.lockfile_raw_mode == view.lockfile_raw_mode
            && entry.threads_len == view.threads_slice.len()
            && entry.pending_len == view.pending_slice.len()
            && entry.folds_fingerprint == folds_fingerprint
        {
            Some(entry.layout.clone())
        } else {
            None
        }
    })
}

pub(super) fn build_unified_layout(view: &UnifiedView<'_>) -> CachedUnifiedLayout {
    let file = &view.files[view.file_index];
    let file_index = view.file_index;
    let annotated = &view.annotated;
    let hunk_breadcrumbs = &view.hunk_breadcrumbs;
    let syntax_ctx = Some((
        view.syntax_context.syntax_set(),
        view.syntax_context.theme(),
    ));
    let comment_wrap_width = view.comment_wrap_width;
    let comments_version = view.comments_version;
    let expanded = view.expanded_ranges;
    let mut expanded_hunks = None;

    let hunk_review_hints: Vec<Option<&'static str>> = if view.diff_ignore_whitespace {
        Vec::new()
    } else {
        file.hunks.iter().map(hunk_review_hint_label).collect()
    };

    let file_paths: Vec<String> = view.files.iter().map(|f| f.path.clone()).collect();
    let clusters = super::clusters::build_diff_clusters_with_paths(
        annotated,
        hunk_breadcrumbs,
        view.moved_code,
        file_index,
        &file_paths,
    );
    let cluster_start_map: HashMap<usize, &str> = clusters
        .iter()
        .map(|cluster| (cluster.start_hunk_idx, cluster.summary.as_str()))
        .collect();

    let mut rows: Vec<UnifiedRow> =
        Vec::with_capacity(annotated.lines.len() + view.lock_summary_lines + clusters.len() + 8);
    let mut cursor_targets: Vec<CommentTarget> = Vec::with_capacity(rows.capacity());
    let mut reaction_targets: Vec<Option<crate::types::ReactionTarget>> =
        Vec::with_capacity(rows.capacity());
    let mut moved_targets: Vec<Option<MovedJumpTarget>> = Vec::with_capacity(rows.capacity());
    let mut diff_line_cursor_map: HashMap<usize, usize> = HashMap::new();
    let mut fold_cursor_map: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut fold_preview_cursor_map: HashMap<usize, FoldPreviewTarget> = HashMap::new();
    let mut density_fold_cursor_map: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut adaptive_fold_cursor_map: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut hunk_header_cursor_map: HashMap<usize, usize> = HashMap::new();
    let mut context_expand_cursor_map: HashMap<usize, ContextExpandTarget> = HashMap::new();
    let mut expanded_context_cursor_map: HashMap<usize, ContextExpandTarget> = HashMap::new();
    let mut cluster_cursor_rows: Vec<usize> = Vec::new();
    let mut hunk_header_rows: Vec<(usize, usize, usize)> = Vec::new();
    let file_path = file.path.clone();

    let push_plain = |rows: &mut Vec<UnifiedRow>,
                      cursor_targets: &mut Vec<CommentTarget>,
                      reaction_targets: &mut Vec<Option<crate::types::ReactionTarget>>,
                      moved_targets: &mut Vec<Option<MovedJumpTarget>>,
                      row: UnifiedRow| {
        rows.push(row);
        cursor_targets.push(CommentTarget::None);
        reaction_targets.push(None);
        moved_targets.push(None);
    };

    if let Some(ref summary) = file.lock_file_summary {
        push_plain(
            &mut rows,
            &mut cursor_targets,
            &mut reaction_targets,
            &mut moved_targets,
            UnifiedRow::LockSummaryHeader,
        );
        for idx in 0..summary.updates.len() {
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::LockSummaryUpdate(idx),
            );
        }
        for idx in 0..summary.added.len() {
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::LockSummaryAdded(idx),
            );
        }
        for idx in 0..summary.removed.len() {
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::LockSummaryRemoved(idx),
            );
        }
        push_plain(
            &mut rows,
            &mut cursor_targets,
            &mut reaction_targets,
            &mut moved_targets,
            UnifiedRow::LockSummaryBlank,
        );
    }

    if let Some(thread_indices) = annotated.comment_map.get(&usize::MAX) {
        for &ti in thread_indices {
            let thread = &view.threads_slice[ti];
            let (replies, reactions) =
                comment_thread_targets(thread, comments_version, syntax_ctx, comment_wrap_width);
            for (offset, (reply, reaction)) in replies.into_iter().zip(reactions).enumerate() {
                rows.push(UnifiedRow::FileComment {
                    thread_idx: ti,
                    offset,
                });
                cursor_targets.push(reply);
                reaction_targets.push(reaction);
                moved_targets.push(None);
            }
        }
    }
    if let Some(pending_indices) = annotated.pending_map.get(&usize::MAX) {
        for &pi in pending_indices {
            let pc = &view.pending_slice[pi];
            let count =
                pending_comment_row_count(pc, comments_version, syntax_ctx, comment_wrap_width);
            for offset in 0..count {
                push_plain(
                    &mut rows,
                    &mut cursor_targets,
                    &mut reaction_targets,
                    &mut moved_targets,
                    UnifiedRow::FilePending {
                        pending_idx: pi,
                        offset,
                    },
                );
            }
        }
    }

    // In smart lockfile mode, show only the structured dependency delta summary
    // and any file-level comments; press `vx` to reveal raw diff hunks.
    if file.lock_file_summary.is_some() && !view.lockfile_raw_mode {
        let maps = DiffCursorMaps {
            comments: Arc::new(cursor_targets),
            reactions: Arc::new(reaction_targets),
            moved: Arc::new(moved_targets),
            ..DiffCursorMaps::default()
        };
        let overview_markers = rows
            .iter()
            .enumerate()
            .filter_map(|(row_idx, row)| match row {
                UnifiedRow::LockSummaryAdded(_) => {
                    Some((row_idx, crate::ui::scrollbar::OverviewMark::Added))
                }
                UnifiedRow::LockSummaryRemoved(_) | UnifiedRow::LockSummaryUpdate(_) => {
                    Some((row_idx, crate::ui::scrollbar::OverviewMark::Removed))
                }
                UnifiedRow::FileComment { .. } | UnifiedRow::FilePending { .. } => {
                    Some((row_idx, crate::ui::scrollbar::OverviewMark::Comment))
                }
                _ => None,
            })
            .collect();
        return CachedUnifiedLayout {
            rows: Arc::new(rows),
            maps,
            hunk_review_hints: Arc::new(Vec::new()),
            hunk_header_rows: Arc::new(Vec::new()),
            overview_markers: Arc::new(overview_markers),
        };
    }

    // Pre-compute indent-only fold info
    let mut indent_fold_skip: HashSet<usize> = HashSet::new();
    let mut indent_fold_starts: HashMap<usize, usize> = HashMap::new();
    let mut indent_fold_block_start: HashMap<usize, usize> = HashMap::new();
    for block in &annotated.paired_blocks {
        let block_end = block.start + block.removed_count + block.added_count;
        let all_indent_only = (block.start..block_end).all(|i| annotated.lines[i].is_indent_only);
        if all_indent_only && block.removed_count + block.added_count > 0 {
            if !view
                .indent_fold_expanded
                .contains(&(file_index, block.start))
            {
                indent_fold_starts.insert(block.start, block.removed_count + block.added_count);
                for i in (block.start + 1)..block_end {
                    indent_fold_skip.insert(i);
                }
            } else {
                for i in block.start..block_end {
                    indent_fold_block_start.insert(i, block.start);
                }
            }
        }
    }

    let sub_map: HashMap<usize, String> = annotated
        .substitutions
        .iter()
        .filter_map(|s| {
            if s.block_index < annotated.paired_blocks.len() {
                let block_start = annotated.paired_blocks[s.block_index].start;
                let summary = s
                    .pairs
                    .iter()
                    .map(|(old, new)| format!("{old} → {new}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                Some((block_start, summary))
            } else {
                None
            }
        })
        .collect();

    let (adaptive_runs, adaptive_expanded_line_to_start) = adaptive_hidden_runs_for_rendering(
        annotated,
        expanded,
        view.adaptive_fold_expanded,
        file_index,
    );
    let adaptive_skip: HashSet<usize> = adaptive_runs
        .iter()
        .flat_map(|(&start, &count)| (start + 1)..start + count)
        .collect();

    let density_all_runs = density_noise_runs(annotated, view.density_mode);
    let density_runs: HashMap<usize, usize> = density_all_runs
        .iter()
        .filter_map(|(&start, &count)| {
            (!view.density_fold_expanded.contains(&(file_index, start))).then_some((start, count))
        })
        .collect();
    let density_skip: HashSet<usize> = density_runs
        .iter()
        .flat_map(|(&start, &count)| (start + 1)..start + count)
        .collect();
    let density_expanded_line_to_start: HashMap<usize, usize> = density_all_runs
        .iter()
        .filter(|(start, _)| view.density_fold_expanded.contains(&(file_index, **start)))
        .flat_map(|(&start, &count)| (start..start + count).map(move |i| (i, start)))
        .collect();

    let mut hunk_count: usize = 0;
    let mut current_hunk_body_start: Option<usize> = None;
    let mut current_hunk_first_code: Option<usize> = None;
    let mut current_hunk_last_code: Option<usize> = None;
    for (line_idx, aline) in annotated.lines.iter().enumerate() {
        let current_idx = rows.len();
        if hunk_count > 0 && aline.kind != AnnotatedLineKind::HunkHeader {
            hunk_header_cursor_map.insert(current_idx, hunk_count - 1);
        }
        if indent_fold_skip.contains(&line_idx)
            || adaptive_skip.contains(&line_idx)
            || density_skip.contains(&line_idx)
        {
            continue;
        }
        if let Some(&hidden_count) = adaptive_runs.get(&line_idx) {
            fold_preview_cursor_map.insert(
                current_idx,
                FoldPreviewTarget::Adaptive {
                    file_index,
                    start: line_idx,
                },
            );
            adaptive_fold_cursor_map.insert(current_idx, (file_index, line_idx));
            current_hunk_first_code.get_or_insert(current_idx);
            current_hunk_last_code = Some(current_idx);
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::AdaptiveFold {
                    line_idx,
                    hidden_count,
                },
            );
            continue;
        }
        if let Some(&hidden_count) = density_runs.get(&line_idx) {
            fold_preview_cursor_map.insert(
                current_idx,
                FoldPreviewTarget::Density {
                    file_index,
                    start: line_idx,
                },
            );
            density_fold_cursor_map.insert(current_idx, (file_index, line_idx));
            current_hunk_first_code.get_or_insert(current_idx);
            current_hunk_last_code = Some(current_idx);
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::DensityFold {
                    line_idx,
                    hidden_count,
                },
            );
            continue;
        }
        if let Some(summary) = sub_map.get(&line_idx) {
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::Substitution {
                    summary: summary.clone(),
                },
            );
        }

        if aline.kind == AnnotatedLineKind::HunkHeader {
            if hunk_count > 0 {
                let prev_hunk = hunk_count - 1;
                if let Some(body_start) = current_hunk_body_start.take() {
                    record_hunk_body_expand_targets(
                        &mut context_expand_cursor_map,
                        prev_hunk,
                        body_start,
                        rows.len(),
                        current_hunk_first_code.take(),
                        current_hunk_last_code.take(),
                    );
                }
                let below_target = ContextExpandTarget::below(prev_hunk);
                if let Some(exp_lines) = expanded.get(&(file_index, below_target)) {
                    let hunks = expanded_hunks.get_or_insert_with(|| {
                        preprocess_hunks(&file.hunks, view.diff_ignore_whitespace)
                    });
                    let exp_range =
                        below_context_window(hunks.as_ref(), prev_hunk, exp_lines.len());
                    for (i, line) in exp_lines.iter().enumerate() {
                        let old_line = exp_range
                            .as_ref()
                            .map(|range| range.old_start + i)
                            .unwrap_or(i + 1);
                        let new_line = exp_range
                            .as_ref()
                            .map(|range| range.new_start + i)
                            .unwrap_or(i + 1);
                        let wrapped_rows = match view.code_wrap_width {
                            Some(width) => wrapped_code_row_count(
                                &format!(" {}", crate::types::replace_tabs(line)),
                                width,
                            ),
                            None => 1,
                        };
                        for wrap_offset in 0..wrapped_rows {
                            let row_idx = rows.len();
                            expanded_context_cursor_map.insert(row_idx, below_target);
                            push_plain(
                                &mut rows,
                                &mut cursor_targets,
                                &mut reaction_targets,
                                &mut moved_targets,
                                UnifiedRow::ExpandedContext {
                                    target: below_target,
                                    line_offset: i,
                                    old_line,
                                    new_line,
                                    wrap_offset,
                                },
                            );
                        }
                    }
                }
                let sep_row = rows.len();
                context_expand_cursor_map.insert(sep_row, below_target);
                push_plain(
                    &mut rows,
                    &mut cursor_targets,
                    &mut reaction_targets,
                    &mut moved_targets,
                    UnifiedRow::HunkSep,
                );
            }
            let above_target = ContextExpandTarget::above(hunk_count);
            if let Some(summary) = cluster_start_map.get(&hunk_count) {
                let row_idx = rows.len();
                cluster_cursor_rows.push(row_idx);
                hunk_header_cursor_map.insert(row_idx, hunk_count);
                context_expand_cursor_map.insert(row_idx, above_target);
                push_plain(
                    &mut rows,
                    &mut cursor_targets,
                    &mut reaction_targets,
                    &mut moved_targets,
                    UnifiedRow::ClusterHeader {
                        summary: (*summary).to_string(),
                    },
                );
            }
            if let Some(exp_lines) = expanded.get(&(file_index, above_target)) {
                let hunks = expanded_hunks.get_or_insert_with(|| {
                    preprocess_hunks(&file.hunks, view.diff_ignore_whitespace)
                });
                let exp_range =
                    expanded_context_window(hunks.as_ref(), hunk_count, exp_lines.len());
                for (i, line) in exp_lines.iter().enumerate() {
                    let old_line = exp_range
                        .as_ref()
                        .map(|range| range.old_start + i)
                        .unwrap_or(i + 1);
                    let new_line = exp_range
                        .as_ref()
                        .map(|range| range.new_start + i)
                        .unwrap_or(i + 1);
                    let wrapped_rows = match view.code_wrap_width {
                        Some(width) => wrapped_code_row_count(
                            &format!(" {}", crate::types::replace_tabs(line)),
                            width,
                        ),
                        None => 1,
                    };
                    for wrap_offset in 0..wrapped_rows {
                        let row_idx = rows.len();
                        expanded_context_cursor_map.insert(row_idx, above_target);
                        push_plain(
                            &mut rows,
                            &mut cursor_targets,
                            &mut reaction_targets,
                            &mut moved_targets,
                            UnifiedRow::ExpandedContext {
                                target: above_target,
                                line_offset: i,
                                old_line,
                                new_line,
                                wrap_offset,
                            },
                        );
                    }
                }
            }
            let hunk_idx = hunk_count;
            hunk_count += 1;
            let row_idx = rows.len();
            hunk_header_cursor_map.insert(row_idx, hunk_idx);
            context_expand_cursor_map.insert(row_idx, above_target);
            hunk_header_rows.push((row_idx, line_idx, hunk_idx));
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::HunkHeader { line_idx, hunk_idx },
            );
            current_hunk_body_start = Some(rows.len());
            current_hunk_first_code = None;
            current_hunk_last_code = None;
        } else if let Some(&block_count) = indent_fold_starts.get(&line_idx) {
            let row_idx = rows.len();
            fold_preview_cursor_map.insert(
                row_idx,
                FoldPreviewTarget::Indent {
                    file_index,
                    start: line_idx,
                },
            );
            fold_cursor_map.insert(row_idx, (file_index, line_idx));
            current_hunk_first_code.get_or_insert(row_idx);
            current_hunk_last_code = Some(row_idx);
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::IndentFold { block_count },
            );
        } else {
            let row_idx = rows.len();
            if let Some(&block_start) = indent_fold_block_start.get(&line_idx) {
                fold_cursor_map.insert(row_idx, (file_index, block_start));
            }
            if let Some(&run_start) = density_expanded_line_to_start.get(&line_idx) {
                density_fold_cursor_map.insert(row_idx, (file_index, run_start));
            }
            if let Some(&run_start) = adaptive_expanded_line_to_start.get(&line_idx) {
                adaptive_fold_cursor_map.insert(row_idx, (file_index, run_start));
            }
            if view.moved_code.block(file_index, aline.diff_idx).is_some() {
                let moved_target =
                    view.moved_code
                        .partner(file_index, aline.diff_idx)
                        .map(|partner| MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                rows.push(UnifiedRow::MovedHeader { line_idx });
                cursor_targets.push(CommentTarget::None);
                reaction_targets.push(None);
                moved_targets.push(moved_target);
            }

            let line_row_idx = rows.len();
            diff_line_cursor_map.insert(aline.diff_idx, line_row_idx);
            current_hunk_first_code.get_or_insert(line_row_idx);
            let comment_target = match aline.kind {
                AnnotatedLineKind::Added | AnnotatedLineKind::Context => {
                    if let Some(line) = aline.new_line {
                        CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        }
                    } else {
                        CommentTarget::None
                    }
                }
                AnnotatedLineKind::Removed => {
                    if let Some(line) = aline.old_line {
                        CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        }
                    } else {
                        CommentTarget::None
                    }
                }
                _ => CommentTarget::None,
            };
            let moved_target = view
                .moved_code
                .partner(file_index, aline.diff_idx)
                .map(|partner| MovedJumpTarget {
                    file_index: partner.partner_file_index,
                    diff_idx: partner.partner_diff_idx,
                });
            let wrapped_rows = match view.code_wrap_width {
                Some(width) => wrapped_code_row_count(&aline.content, width),
                None => 1,
            };
            for wrap_offset in 0..wrapped_rows {
                let wrapped_row_idx = rows.len();
                if wrap_offset > 0 {
                    if let Some(&block_start) = indent_fold_block_start.get(&line_idx) {
                        fold_cursor_map.insert(wrapped_row_idx, (file_index, block_start));
                    }
                    if let Some(&run_start) = density_expanded_line_to_start.get(&line_idx) {
                        density_fold_cursor_map.insert(wrapped_row_idx, (file_index, run_start));
                    }
                    if let Some(&run_start) = adaptive_expanded_line_to_start.get(&line_idx) {
                        adaptive_fold_cursor_map.insert(wrapped_row_idx, (file_index, run_start));
                    }
                }
                rows.push(UnifiedRow::DiffLine {
                    line_idx,
                    wrap_offset,
                });
                cursor_targets.push(comment_target.clone());
                reaction_targets.push(None);
                moved_targets.push(moved_target);
                current_hunk_last_code = Some(wrapped_row_idx);
            }

            for ann_idx in 0..aline.ci_annotations.len() {
                push_plain(
                    &mut rows,
                    &mut cursor_targets,
                    &mut reaction_targets,
                    &mut moved_targets,
                    UnifiedRow::CiAnnotation { line_idx, ann_idx },
                );
            }
            if let Some(thread_indices) = annotated.comment_map.get(&aline.diff_idx) {
                for &ti in thread_indices {
                    let thread = &view.threads_slice[ti];
                    let (replies, reactions) = comment_thread_targets(
                        thread,
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    for (offset, (reply, reaction)) in
                        replies.into_iter().zip(reactions).enumerate()
                    {
                        rows.push(UnifiedRow::LineComment {
                            thread_idx: ti,
                            offset,
                        });
                        cursor_targets.push(reply);
                        reaction_targets.push(reaction);
                        moved_targets.push(None);
                    }
                }
            }
            if let Some(pending_indices) = annotated.pending_map.get(&aline.diff_idx) {
                for &pi in pending_indices {
                    let pc = &view.pending_slice[pi];
                    let count = pending_comment_row_count(
                        pc,
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    for offset in 0..count {
                        push_plain(
                            &mut rows,
                            &mut cursor_targets,
                            &mut reaction_targets,
                            &mut moved_targets,
                            UnifiedRow::LinePending {
                                pending_idx: pi,
                                offset,
                            },
                        );
                    }
                }
            }
        }
    }

    if hunk_count > 0 {
        let last_hunk = hunk_count - 1;
        if let Some(body_start) = current_hunk_body_start.take() {
            record_hunk_body_expand_targets(
                &mut context_expand_cursor_map,
                last_hunk,
                body_start,
                rows.len(),
                current_hunk_first_code.take(),
                current_hunk_last_code.take(),
            );
        }
        let tail_target = ContextExpandTarget::below(last_hunk);
        if let Some(exp_lines) = expanded.get(&(file_index, tail_target)) {
            let hunks = expanded_hunks
                .get_or_insert_with(|| preprocess_hunks(&file.hunks, view.diff_ignore_whitespace));
            let exp_range = below_context_window(hunks.as_ref(), last_hunk, exp_lines.len());
            for (i, line) in exp_lines.iter().enumerate() {
                let old_line = exp_range
                    .as_ref()
                    .map(|range| range.old_start + i)
                    .unwrap_or(i + 1);
                let new_line = exp_range
                    .as_ref()
                    .map(|range| range.new_start + i)
                    .unwrap_or(i + 1);
                let wrapped_rows = match view.code_wrap_width {
                    Some(width) => wrapped_code_row_count(
                        &format!(" {}", crate::types::replace_tabs(line)),
                        width,
                    ),
                    None => 1,
                };
                for wrap_offset in 0..wrapped_rows {
                    let row_idx = rows.len();
                    expanded_context_cursor_map.insert(row_idx, tail_target);
                    push_plain(
                        &mut rows,
                        &mut cursor_targets,
                        &mut reaction_targets,
                        &mut moved_targets,
                        UnifiedRow::ExpandedContext {
                            target: tail_target,
                            line_offset: i,
                            old_line,
                            new_line,
                            wrap_offset,
                        },
                    );
                }
            }
        }
    }

    if file.truncated {
        push_plain(
            &mut rows,
            &mut cursor_targets,
            &mut reaction_targets,
            &mut moved_targets,
            UnifiedRow::Truncated,
        );
    }

    let maps = DiffCursorMaps {
        indent_fold: Arc::new(fold_cursor_map),
        fold_preview: Arc::new(fold_preview_cursor_map),
        density_fold: Arc::new(density_fold_cursor_map),
        adaptive_fold: Arc::new(adaptive_fold_cursor_map),
        fold_anchor: Arc::new(HashMap::new()),
        hunk_header: Arc::new(hunk_header_cursor_map),
        context_expand: Arc::new(context_expand_cursor_map),
        expanded_context: Arc::new(expanded_context_cursor_map),
        cluster_rows: Arc::new(cluster_cursor_rows),
        comments: Arc::new(cursor_targets),
        left_comments: Arc::new(Vec::new()),
        reactions: Arc::new(reaction_targets),
        moved: Arc::new(moved_targets),
        diff_lines: Arc::new(diff_line_cursor_map),
    };

    let overview_markers: Vec<(usize, crate::ui::scrollbar::OverviewMark)> = rows
        .iter()
        .enumerate()
        .filter_map(|(row_idx, row)| match row {
            UnifiedRow::DiffLine { line_idx, .. } => match annotated.lines[*line_idx].kind {
                AnnotatedLineKind::Added => {
                    Some((row_idx, crate::ui::scrollbar::OverviewMark::Added))
                }
                AnnotatedLineKind::Removed => {
                    Some((row_idx, crate::ui::scrollbar::OverviewMark::Removed))
                }
                _ => None,
            },
            UnifiedRow::CiAnnotation { .. } => {
                Some((row_idx, crate::ui::scrollbar::OverviewMark::CiError))
            }
            UnifiedRow::FileComment { .. }
            | UnifiedRow::FilePending { .. }
            | UnifiedRow::LineComment { .. }
            | UnifiedRow::LinePending { .. } => {
                Some((row_idx, crate::ui::scrollbar::OverviewMark::Comment))
            }
            _ => None,
        })
        .collect();

    CachedUnifiedLayout {
        rows: Arc::new(rows),
        maps,
        hunk_review_hints: Arc::new(hunk_review_hints),
        hunk_header_rows: Arc::new(hunk_header_rows),
        overview_markers: Arc::new(overview_markers),
    }
}

pub(super) fn get_or_build_unified_layout(view: &UnifiedView<'_>) -> CachedUnifiedLayout {
    let folds_fingerprint = unified_folds_fingerprint(
        view.file_index,
        view.expanded_ranges,
        view.adaptive_fold_expanded,
        view.indent_fold_expanded,
        view.density_fold_expanded,
    );
    if let Some(cached) = cached_unified_layout(view, folds_fingerprint) {
        return cached;
    }

    let layout = build_unified_layout(view);
    let file = &view.files[view.file_index];
    UNIFIED_LAYOUT_CACHE.with(|cell| {
        *cell.borrow_mut() = Some(UnifiedLayoutCacheEntry {
            annotated: Arc::clone(&view.annotated),
            hunk_breadcrumbs: Arc::clone(&view.hunk_breadcrumbs),
            file_index: view.file_index,
            comment_wrap_width: view.comment_wrap_width,
            code_wrap_width: view.code_wrap_width,
            density_mode: view.density_mode,
            diff_ignore_whitespace: view.diff_ignore_whitespace,
            truncated: file.truncated,
            lock_summary_lines: view.lock_summary_lines,
            lockfile_raw_mode: view.lockfile_raw_mode,
            threads_len: view.threads_slice.len(),
            pending_len: view.pending_slice.len(),
            folds_fingerprint,
            layout: layout.clone(),
        });
    });
    layout
}
