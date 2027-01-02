use super::*;

/// Build a mapping from diff_idx to annotated line index.
pub(super) fn build_diff_idx_map(annotated: &AnnotatedDiff) -> HashMap<usize, usize> {
    annotated
        .lines
        .iter()
        .enumerate()
        .map(|(i, al)| (al.diff_idx, i))
        .collect()
}

pub(super) fn record_indent_fold(
    map: &mut std::collections::HashMap<usize, (usize, usize)>,
    cursor_row: usize,
    file_index: usize,
    block_start: usize,
) {
    map.insert(cursor_row, (file_index, block_start));
}

pub(super) fn expanded_context_row(line: &str, old_line: usize, new_line: usize) -> SideBySideRow {
    let line = crate::types::replace_tabs(line);
    SideBySideRow {
        left: SideCell::ExpandedContext(line.clone()),
        right: SideCell::ExpandedContext(line),
        left_line_no: Some(old_line as u64),
        right_line_no: Some(new_line as u64),
        left_diff_idx: None,
        right_diff_idx: None,
        left_importance: LineImportance::High,
        right_importance: LineImportance::High,
        left_reformat_significant: false,
        right_reformat_significant: false,
        wrap_offset: 0,
    }
}

pub(super) struct SideLayoutInput<'a> {
    pub(super) files: &'a [DiffFile],
    pub(super) file_index: usize,
    pub(super) comments_version: usize,
    pub(super) syntax_ctx: (&'a SyntaxSet, &'a Theme),
    pub(super) ignore_whitespace: bool,
    pub(super) expanded_ranges: &'a HashMap<(usize, ContextExpandTarget), Vec<String>>,
    pub(super) adaptive_fold_expanded: &'a HashSet<(usize, usize)>,
    pub(super) density_mode: DensityMode,
    pub(super) density_fold_expanded: &'a HashSet<(usize, usize)>,
    pub(super) indent_fold_expanded: &'a HashSet<(usize, usize)>,
    pub(super) moved_code: &'a MovedCodeMap,
    pub(super) comment_wrap_width: usize,
    pub(super) code_wrap_width: Option<usize>,
    pub(super) lockfile_raw_mode: bool,
}

fn push_smart_lockfile_rows(
    summary: &crate::pipeline::lockfile::LockFileSummary,
    rows: &mut Vec<SideBySideRow>,
    row_count: &mut usize,
    vis_start: usize,
    vis_end: usize,
) {
    let mut push_row = |row: SideBySideRow| {
        if *row_count >= vis_start && *row_count < vis_end {
            rows.push(row);
        }
        *row_count += 1;
    };

    let mut stats = Vec::new();
    if !summary.updates.is_empty() {
        stats.push(format!("↑{}", summary.updates.len()));
    }
    if !summary.added.is_empty() {
        stats.push(format!("+{}", summary.added.len()));
    }
    if !summary.removed.is_empty() {
        stats.push(format!("-{}", summary.removed.len()));
    }
    let banner = format!(" Smart lockfile delta · {} · vx raw", stats.join(" "));
    push_row(SideBySideRow {
        left: SideCell::Header(banner.clone()),
        right: SideCell::Header(banner),
        left_line_no: None,
        right_line_no: None,
        left_diff_idx: None,
        right_diff_idx: None,
        left_importance: LineImportance::High,
        right_importance: LineImportance::High,
        left_reformat_significant: false,
        right_reformat_significant: false,
        wrap_offset: 0,
    });

    let name_width = summary
        .updates
        .iter()
        .map(|u| u.name.len())
        .chain(summary.added.iter().map(|p| p.name.len()))
        .chain(summary.removed.iter().map(|p| p.name.len()))
        .max()
        .unwrap_or(12)
        .clamp(12, 36);

    let mut left_num: u64 = 1;
    let mut right_num: u64 = 1;

    if !summary.updates.is_empty() {
        let heading = format!("— Upgraded / Changed ({}) —", summary.updates.len());
        push_row(SideBySideRow {
            left: SideCell::Header(heading.clone()),
            right: SideCell::Header(heading),
            left_line_no: None,
            right_line_no: None,
            left_diff_idx: None,
            right_diff_idx: None,
            left_importance: LineImportance::High,
            right_importance: LineImportance::High,
            left_reformat_significant: false,
            right_reformat_significant: false,
            wrap_offset: 0,
        });
        for upd in &summary.updates {
            let label = upd.change_type.label();
            let badge = if label.is_empty() {
                String::new()
            } else {
                format!("  [{label}]")
            };
            let left_text = format!("{:<w$}  {}", upd.name, upd.from, w = name_width);
            let right_plain = format!("{:<w$}  {}", upd.name, upd.to, w = name_width);
            let right_text = format!("{right_plain}{badge}");
            push_row(SideBySideRow {
                left: SideCell::Removed(left_text.clone(), Some(right_plain)),
                right: SideCell::Added(right_text, Some(left_text)),
                left_line_no: Some(left_num),
                right_line_no: Some(right_num),
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            });
            left_num += 1;
            right_num += 1;
        }
    }

    if !summary.added.is_empty() {
        let heading = format!("— Added ({}) —", summary.added.len());
        push_row(SideBySideRow {
            left: SideCell::Header(heading.clone()),
            right: SideCell::Header(heading),
            left_line_no: None,
            right_line_no: None,
            left_diff_idx: None,
            right_diff_idx: None,
            left_importance: LineImportance::High,
            right_importance: LineImportance::High,
            left_reformat_significant: false,
            right_reformat_significant: false,
            wrap_offset: 0,
        });
        for pkg in &summary.added {
            let right_text = format!("{:<w$}  {}  [+new]", pkg.name, pkg.version, w = name_width);
            push_row(SideBySideRow {
                left: SideCell::Empty,
                right: SideCell::Added(right_text, None),
                left_line_no: None,
                right_line_no: Some(right_num),
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            });
            right_num += 1;
        }
    }

    if !summary.removed.is_empty() {
        let heading = format!("— Removed ({}) —", summary.removed.len());
        push_row(SideBySideRow {
            left: SideCell::Header(heading.clone()),
            right: SideCell::Header(heading),
            left_line_no: None,
            right_line_no: None,
            left_diff_idx: None,
            right_diff_idx: None,
            left_importance: LineImportance::High,
            right_importance: LineImportance::High,
            left_reformat_significant: false,
            right_reformat_significant: false,
            wrap_offset: 0,
        });
        for pkg in &summary.removed {
            let left_text = format!(
                "{:<w$}  {}  [-removed]",
                pkg.name,
                pkg.version,
                w = name_width
            );
            push_row(SideBySideRow {
                left: SideCell::Removed(left_text, None),
                right: SideCell::Empty,
                left_line_no: Some(left_num),
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            });
            left_num += 1;
        }
    }
}

pub(super) fn build_side_by_side_layout(
    annotated: &AnnotatedDiff,
    threads_slice: &[CommentThread],
    pending_slice: &[PendingReviewComment],
    vis_start: usize,
    vis_end: usize,
    input: &SideLayoutInput<'_>,
    hunk_breadcrumbs: &[Option<String>],
) -> (Vec<SideBySideRow>, usize, DiffCursorMaps) {
    let mut rows = Vec::new();
    let mut row_count: usize = 0;
    let mut cursor_targets: Vec<CommentTarget> = Vec::new();
    let mut left_cursor_targets: Vec<CommentTarget> = Vec::new();
    let mut reaction_targets: Vec<Option<crate::types::ReactionTarget>> = Vec::new();
    let mut moved_targets: Vec<Option<MovedJumpTarget>> = Vec::new();
    let mut diff_line_cursor_map: std::collections::HashMap<usize, usize> =
        std::collections::HashMap::new();
    let file_path = input
        .files
        .get(input.file_index)
        .map(|f| f.path.clone())
        .unwrap_or_default();
    let comments_version = input.comments_version;
    let syntax_ctx = Some(input.syntax_ctx);
    let comment_wrap_width = input.comment_wrap_width;

    // Helper to record comment/reaction targets for a comment thread span
    let record_thread_targets =
        |cursor_targets: &mut Vec<CommentTarget>,
         reaction_targets: &mut Vec<Option<crate::types::ReactionTarget>>,
         start_idx: usize,
         count: usize,
         thread: &CommentThread| {
            if let Some(first) = thread.comments.first() {
                let (thread_reply_targets, thread_reaction_targets) = comment_side_thread_targets(
                    thread,
                    comments_version,
                    syntax_ctx,
                    comment_wrap_width,
                );
                for idx in start_idx..start_idx + count {
                    if idx < cursor_targets.len() {
                        cursor_targets[idx] = thread_reply_targets
                            .get(idx - start_idx)
                            .cloned()
                            .unwrap_or(CommentTarget::Reply {
                                comment_id: first.id,
                            });
                        reaction_targets[idx] = thread_reaction_targets
                            .get(idx - start_idx)
                            .cloned()
                            .unwrap_or(Some(crate::types::ReactionTarget::ReviewComment(first.id)));
                    }
                }
            }
        };

    // File-level comments
    if let Some(thread_indices) = annotated.comment_map.get(&usize::MAX) {
        for &ti in thread_indices {
            let thread = &threads_slice[ti];
            let count = side_comment_row_count(thread, comments_version, comment_wrap_width);
            let start = row_count;
            let end = row_count + count;
            if end > vis_start && row_count < vis_end {
                for r in comment_side_rows(thread, comments_version, syntax_ctx, comment_wrap_width)
                {
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(r);
                    }
                    row_count += 1;
                }
            } else {
                row_count += count;
            }
            // Ensure cursor_targets is large enough
            while cursor_targets.len() < row_count {
                cursor_targets.push(CommentTarget::None);
                reaction_targets.push(None);
            }
            record_thread_targets(
                &mut cursor_targets,
                &mut reaction_targets,
                start,
                count,
                thread,
            );
        }
    }
    if let Some(pending_indices) = annotated.pending_map.get(&usize::MAX) {
        for &pi in pending_indices {
            let pc = &pending_slice[pi];
            let count = side_pending_row_count(pc, comments_version, comment_wrap_width);
            let end = row_count + count;
            if end > vis_start && row_count < vis_end {
                for r in
                    pending_comment_side_rows(pc, comments_version, syntax_ctx, comment_wrap_width)
                {
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(r);
                    }
                    row_count += 1;
                }
            } else {
                row_count += count;
            }
        }
    }

    // Helper closure to insert comments for a given diff_idx
    let insert_comments =
        |rows: &mut Vec<SideBySideRow>,
         row_count: &mut usize,
         diff_idx: usize,
         annotated: &AnnotatedDiff,
         threads_slice: &[CommentThread],
         pending_slice: &[PendingReviewComment],
         cursor_targets: &mut Vec<CommentTarget>,
         reaction_targets: &mut Vec<Option<crate::types::ReactionTarget>>| {
            if let Some(thread_indices) = annotated.comment_map.get(&diff_idx) {
                for &ti in thread_indices {
                    let thread = &threads_slice[ti];
                    let count =
                        side_comment_row_count(thread, comments_version, comment_wrap_width);
                    let start = *row_count;
                    let end = *row_count + count;
                    if end > vis_start && *row_count < vis_end {
                        for r in comment_side_rows(
                            thread,
                            comments_version,
                            syntax_ctx,
                            comment_wrap_width,
                        ) {
                            if *row_count >= vis_start && *row_count < vis_end {
                                rows.push(r);
                            }
                            *row_count += 1;
                        }
                    } else {
                        *row_count += count;
                    }
                    // Ensure cursor_targets is large enough
                    while cursor_targets.len() < *row_count {
                        cursor_targets.push(CommentTarget::None);
                        reaction_targets.push(None);
                    }
                    record_thread_targets(cursor_targets, reaction_targets, start, count, thread);
                }
            }
            if let Some(pending_indices) = annotated.pending_map.get(&diff_idx) {
                for &pi in pending_indices {
                    let pc = &pending_slice[pi];
                    let count = side_pending_row_count(pc, comments_version, comment_wrap_width);
                    let end = *row_count + count;
                    if end > vis_start && *row_count < vis_end {
                        for r in pending_comment_side_rows(
                            pc,
                            comments_version,
                            syntax_ctx,
                            comment_wrap_width,
                        ) {
                            if *row_count >= vis_start && *row_count < vis_end {
                                rows.push(r);
                            }
                            *row_count += 1;
                        }
                    } else {
                        *row_count += count;
                    }
                }
            }
        };

    let file_index = input.file_index;
    if let Some(summary) = input
        .files
        .get(file_index)
        .and_then(|file| file.lock_file_summary.as_ref())
    {
        if !input.lockfile_raw_mode {
            push_smart_lockfile_rows(summary, &mut rows, &mut row_count, vis_start, vis_end);
            cursor_targets.resize(row_count, CommentTarget::None);
            left_cursor_targets.resize(row_count, CommentTarget::None);
            reaction_targets.resize(row_count, None);
            moved_targets.resize(row_count, None);
            let maps = DiffCursorMaps {
                comments: Arc::new(cursor_targets),
                left_comments: Arc::new(left_cursor_targets),
                reactions: Arc::new(reaction_targets),
                moved: Arc::new(moved_targets),
                diff_lines: Arc::new(diff_line_cursor_map),
                ..DiffCursorMaps::default()
            };
            if let Some(wrap_width) = input.code_wrap_width
                && vis_start == 0
                && vis_end == usize::MAX
            {
                return expand_side_rows_for_wrap(rows, maps, wrap_width);
            }
            return (rows, row_count, maps);
        }

        let raw_banner = " Raw lockfile diff · vx smart".to_string();
        if row_count >= vis_start && row_count < vis_end {
            rows.push(SideBySideRow {
                left: SideCell::Header(raw_banner.clone()),
                right: SideCell::Header(raw_banner),
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            });
        }
        row_count += 1;
    }

    let hunks = input
        .files
        .get(file_index)
        .map(|file| preprocess_hunks(&file.hunks, input.ignore_whitespace))
        .unwrap_or_default();
    let expanded = input.expanded_ranges;
    let hunk_review_hints: Vec<Option<&'static str>> = if input.ignore_whitespace {
        Vec::new()
    } else {
        input
            .files
            .get(file_index)
            .map(|file| file.hunks.iter().map(hunk_review_hint_label).collect())
            .unwrap_or_default()
    };

    // Pre-compute substitution summary map
    let sub_map: std::collections::HashMap<usize, String> = annotated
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
    let file_paths: Vec<String> = input.files.iter().map(|f| f.path.clone()).collect();
    let clusters = super::clusters::build_diff_clusters_with_paths(
        annotated,
        hunk_breadcrumbs,
        input.moved_code,
        file_index,
        &file_paths,
    );
    let cluster_start_map: std::collections::HashMap<usize, &str> = clusters
        .iter()
        .map(|cluster| (cluster.start_hunk_idx, cluster.summary.as_str()))
        .collect();

    let density_mode = input.density_mode;
    let density_all_runs = density_noise_runs(annotated, density_mode);
    let density_runs: HashMap<usize, usize> = density_all_runs
        .iter()
        .filter_map(|(&start, &count)| {
            (!input.density_fold_expanded.contains(&(file_index, start))).then_some((start, count))
        })
        .collect();
    let density_expanded_line_to_start: std::collections::HashMap<usize, usize> = density_all_runs
        .iter()
        .filter(|(start, _)| input.density_fold_expanded.contains(&(file_index, **start)))
        .flat_map(|(&start, &count)| (start..start + count).map(move |i| (i, start)))
        .collect();
    let (adaptive_runs, adaptive_expanded_line_to_start) = adaptive_hidden_runs_for_rendering(
        annotated,
        expanded,
        input.adaptive_fold_expanded,
        file_index,
    );
    let mut density_fold_cursor_map: std::collections::HashMap<usize, (usize, usize)> =
        std::collections::HashMap::new();
    let mut adaptive_fold_cursor_map: std::collections::HashMap<usize, (usize, usize)> =
        std::collections::HashMap::new();
    let mut indent_fold_cursor_map: std::collections::HashMap<usize, (usize, usize)> =
        std::collections::HashMap::new();
    let mut fold_preview_cursor_map: std::collections::HashMap<usize, FoldPreviewTarget> =
        std::collections::HashMap::new();
    let mut fold_anchor_cursor_map: std::collections::HashMap<usize, (usize, usize)> =
        std::collections::HashMap::new();

    let mut line_idx = 0;
    let mut block_idx = 0;
    let mut hunk_count: usize = 0;
    let mut current_hunk_body_start: Option<usize> = None;
    let mut current_hunk_first_code: Option<usize> = None;
    let mut current_hunk_last_code: Option<usize> = None;
    let mut hunk_header_cursor_map: std::collections::HashMap<usize, usize> =
        std::collections::HashMap::new();
    let mut context_expand_cursor_map: std::collections::HashMap<usize, ContextExpandTarget> =
        std::collections::HashMap::new();
    let mut expanded_context_cursor_map: std::collections::HashMap<usize, ContextExpandTarget> =
        std::collections::HashMap::new();
    let mut cluster_cursor_rows = Vec::new();
    while line_idx < annotated.lines.len() {
        if hunk_count > 0 && annotated.lines[line_idx].kind != AnnotatedLineKind::HunkHeader {
            hunk_header_cursor_map.insert(row_count, hunk_count - 1);
        }
        // Density fold: signal peeks first line; other modes keep a quiet placeholder
        if let Some(&count) = density_runs.get(&line_idx) {
            fold_preview_cursor_map.insert(
                row_count,
                FoldPreviewTarget::Density {
                    file_index,
                    start: line_idx,
                },
            );
            density_fold_cursor_map.insert(row_count, (file_index, line_idx));
            current_hunk_first_code.get_or_insert(row_count);
            current_hunk_last_code = Some(row_count);
            fold_anchor_cursor_map.insert(
                row_count,
                (
                    annotated.lines[line_idx].diff_idx,
                    row_count.saturating_sub(vis_start),
                ),
            );
            if row_count >= vis_start && row_count < vis_end {
                let first = &annotated.lines[line_idx];
                let row = if density_mode == DensityMode::Signal {
                    signal_density_fold_row(first, &annotated.lines[line_idx..line_idx + count])
                } else {
                    let label = density_placeholder_label(density_mode, count);
                    SideBySideRow {
                        left: SideCell::Fold(label.clone()),
                        right: SideCell::Fold(label),
                        left_line_no: None,
                        right_line_no: None,
                        left_diff_idx: Some(first.diff_idx),
                        right_diff_idx: None,
                        left_importance: LineImportance::Low,
                        right_importance: LineImportance::Low,
                        left_reformat_significant: false,
                        right_reformat_significant: false,
                        wrap_offset: 0,
                    }
                };
                rows.push(row);
            }
            row_count += 1;
            let end = line_idx + count;
            while block_idx < annotated.paired_blocks.len()
                && annotated.paired_blocks[block_idx].start < end
            {
                block_idx += 1;
            }
            line_idx = end;
            continue;
        }

        // Check if this line starts a paired block
        if block_idx < annotated.paired_blocks.len()
            && annotated.paired_blocks[block_idx].start == line_idx
        {
            // Substitution summary before paired block
            if let Some(summary) = sub_map.get(&line_idx) {
                if row_count >= vis_start && row_count < vis_end {
                    let sub_text =
                        format!(" {} {summary}", crate::ui::icons::substitution_symbol());
                    rows.push(SideBySideRow {
                        left: SideCell::Header(sub_text.clone()),
                        right: SideCell::Header(sub_text),
                        left_line_no: None,
                        right_line_no: None,
                        left_diff_idx: None,
                        right_diff_idx: None,
                        left_importance: LineImportance::High,
                        right_importance: LineImportance::High,
                        left_reformat_significant: false,
                        right_reformat_significant: false,
                        wrap_offset: 0,
                    });
                }
                row_count += 1;
            }

            let block = &annotated.paired_blocks[block_idx];
            let block_end = block.start + block.removed_count + block.added_count;
            let all_indent_only =
                (block.start..block_end).all(|i| annotated.lines[i].is_indent_only);

            if all_indent_only
                && block.removed_count + block.added_count > 0
                && !input
                    .indent_fold_expanded
                    .contains(&(file_index, block.start))
            {
                // Folded: show single placeholder row
                record_indent_fold(
                    &mut indent_fold_cursor_map,
                    row_count,
                    file_index,
                    block.start,
                );
                current_hunk_first_code.get_or_insert(row_count);
                current_hunk_last_code = Some(row_count);
                fold_preview_cursor_map.insert(
                    row_count,
                    FoldPreviewTarget::Indent {
                        file_index,
                        start: block.start,
                    },
                );
                let reindented_lines = (block.removed_count + block.added_count) / 2;
                if row_count >= vis_start && row_count < vis_end {
                    let label = format!(" ⋯ {} re-indented lines ⋯", reindented_lines);
                    rows.push(SideBySideRow {
                        left: SideCell::Fold(label.clone()),
                        right: SideCell::Fold(label),
                        left_line_no: None,
                        right_line_no: None,
                        left_diff_idx: Some(annotated.lines[block.start].diff_idx),
                        right_diff_idx: None,
                        left_importance: LineImportance::Trivial,
                        right_importance: LineImportance::Trivial,
                        left_reformat_significant: false,
                        right_reformat_significant: false,
                        wrap_offset: 0,
                    });
                }
                row_count += 1;
                line_idx = block_end;
                block_idx += 1;
                continue;
            }

            let rem_start = block.start;
            let add_start = block.start + block.removed_count;

            for (rem_offset, add_offset) in block.side_by_side_rows() {
                let rem_idx = rem_offset.map(|o| rem_start + o);
                let add_idx = add_offset.map(|o| add_start + o);
                let expanded_run = rem_idx
                    .and_then(|idx| density_expanded_line_to_start.get(&idx))
                    .or_else(|| add_idx.and_then(|idx| density_expanded_line_to_start.get(&idx)));
                if let Some(&run_start) = expanded_run {
                    density_fold_cursor_map.insert(row_count, (file_index, run_start));
                }
                current_hunk_first_code.get_or_insert(row_count);
                current_hunk_last_code = Some(row_count);
                if row_count >= vis_start && row_count < vis_end {
                    let left = match rem_idx {
                        Some(idx) => {
                            let al = &annotated.lines[idx];
                            SideCell::Removed(al.content.clone(), al.paired_content.clone())
                        }
                        None => SideCell::Empty,
                    };
                    let right = match add_idx {
                        Some(idx) => {
                            let al = &annotated.lines[idx];
                            SideCell::Added(al.content.clone(), al.paired_content.clone())
                        }
                        None => SideCell::Empty,
                    };
                    rows.push(SideBySideRow {
                        left,
                        right,
                        left_line_no: rem_idx.and_then(|idx| annotated.lines[idx].old_line),
                        right_line_no: add_idx.and_then(|idx| annotated.lines[idx].new_line),
                        left_diff_idx: rem_idx.map(|idx| annotated.lines[idx].diff_idx),
                        right_diff_idx: add_idx.map(|idx| annotated.lines[idx].diff_idx),
                        left_importance: rem_idx
                            .map(|idx| annotated.lines[idx].importance)
                            .unwrap_or(LineImportance::High),
                        right_importance: add_idx
                            .map(|idx| annotated.lines[idx].importance)
                            .unwrap_or(LineImportance::High),
                        left_reformat_significant: rem_idx
                            .is_some_and(|idx| annotated.lines[idx].is_reformat_significant),
                        right_reformat_significant: add_idx
                            .is_some_and(|idx| annotated.lines[idx].is_reformat_significant),
                        wrap_offset: 0,
                    });
                }
                // Record comment target for paired block row
                while cursor_targets.len() <= row_count {
                    cursor_targets.push(CommentTarget::None);
                    reaction_targets.push(None);
                }
                while moved_targets.len() <= row_count {
                    moved_targets.push(None);
                }
                if let Some(idx) = add_idx {
                    if let Some(line) = annotated.lines[idx].new_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    let diff_idx = annotated.lines[idx].diff_idx;
                    diff_line_cursor_map.insert(diff_idx, row_count);
                    if let Some(partner) = input.moved_code.partner(file_index, diff_idx) {
                        moved_targets[row_count] = Some(MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                    }
                } else if let Some(idx) = rem_idx {
                    if let Some(line) = annotated.lines[idx].old_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    let diff_idx = annotated.lines[idx].diff_idx;
                    diff_line_cursor_map.insert(diff_idx, row_count);
                    if let Some(partner) = input.moved_code.partner(file_index, diff_idx) {
                        moved_targets[row_count] = Some(MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                    }
                }
                if let Some(idx) = rem_idx {
                    left_cursor_targets.resize(row_count + 1, CommentTarget::None);
                    if let Some(line) = annotated.lines[idx].old_line {
                        left_cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    diff_line_cursor_map.insert(annotated.lines[idx].diff_idx, row_count);
                }
                row_count += 1;

                // Comments for removed line
                if let Some(idx) = rem_idx {
                    let diff_idx = annotated.lines[idx].diff_idx;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
                // Comments for added line
                if let Some(idx) = add_idx {
                    let diff_idx = annotated.lines[idx].diff_idx;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
            }

            line_idx = block.start + block.removed_count + block.added_count;
            block_idx += 1;
        } else {
            let aline = &annotated.lines[line_idx];
            // Adaptive hidden: skip and show placeholder for consecutive hidden runs
            if let Some(&count) = adaptive_runs.get(&line_idx) {
                let run_start = line_idx;
                line_idx += count;
                fold_preview_cursor_map.insert(
                    row_count,
                    FoldPreviewTarget::Adaptive {
                        file_index,
                        start: run_start,
                    },
                );
                adaptive_fold_cursor_map.insert(row_count, (file_index, run_start));
                fold_anchor_cursor_map.insert(
                    row_count,
                    (
                        annotated.lines[run_start].diff_idx,
                        row_count.saturating_sub(vis_start),
                    ),
                );
                current_hunk_first_code.get_or_insert(row_count);
                current_hunk_last_code = Some(row_count);
                if row_count >= vis_start && row_count < vis_end {
                    let label = format!(" ⋯ {} lines ⋯", count);
                    rows.push(SideBySideRow {
                        left: SideCell::Fold(label.clone()),
                        right: SideCell::Fold(label),
                        left_line_no: None,
                        right_line_no: None,
                        left_diff_idx: Some(annotated.lines[run_start].diff_idx),
                        right_diff_idx: None,
                        left_importance: LineImportance::High,
                        right_importance: LineImportance::High,
                        left_reformat_significant: false,
                        right_reformat_significant: false,
                        wrap_offset: 0,
                    });
                }
                row_count += 1;
                continue;
            }
            match aline.kind {
                AnnotatedLineKind::HunkHeader => {
                    // Emit expanded context below previous hunk, then separator between hunks.
                    if hunk_count > 0 {
                        let prev_hunk = hunk_count - 1;
                        if let Some(body_start) = current_hunk_body_start.take() {
                            record_hunk_body_expand_targets(
                                &mut context_expand_cursor_map,
                                prev_hunk,
                                body_start,
                                row_count,
                                current_hunk_first_code.take(),
                                current_hunk_last_code.take(),
                            );
                        }
                        let below_target = ContextExpandTarget::below(prev_hunk);
                        if let Some(exp_lines) = expanded.get(&(file_index, below_target)) {
                            let exp_range =
                                below_context_window(&hunks, prev_hunk, exp_lines.len());
                            for (i, line) in exp_lines.iter().enumerate() {
                                expanded_context_cursor_map.insert(row_count, below_target);
                                if row_count >= vis_start && row_count < vis_end {
                                    let old_line = exp_range
                                        .as_ref()
                                        .map(|range| range.old_start + i)
                                        .unwrap_or(i + 1);
                                    let new_line = exp_range
                                        .as_ref()
                                        .map(|range| range.new_start + i)
                                        .unwrap_or(i + 1);
                                    rows.push(expanded_context_row(line, old_line, new_line));
                                }
                                while cursor_targets.len() <= row_count {
                                    cursor_targets.push(CommentTarget::None);
                                    reaction_targets.push(None);
                                }
                                while moved_targets.len() <= row_count {
                                    moved_targets.push(None);
                                }
                                row_count += 1;
                            }
                        }
                        context_expand_cursor_map.insert(row_count, below_target);
                        if row_count >= vis_start && row_count < vis_end {
                            rows.push(SideBySideRow {
                                left: SideCell::Empty,
                                right: SideCell::Empty,
                                left_line_no: None,
                                right_line_no: None,
                                left_diff_idx: None,
                                right_diff_idx: None,
                                left_importance: LineImportance::High,
                                right_importance: LineImportance::High,
                                left_reformat_significant: false,
                                right_reformat_significant: false,
                                wrap_offset: 0,
                            });
                        }
                        row_count += 1;
                    }
                    let above_target = ContextExpandTarget::above(hunk_count);
                    let bc = hunk_breadcrumbs.get(hunk_count).cloned().flatten();
                    if let Some(summary) = cluster_start_map.get(&hunk_count) {
                        cluster_cursor_rows.push(row_count);
                        hunk_header_cursor_map.insert(row_count, hunk_count);
                        context_expand_cursor_map.insert(row_count, above_target);
                        if row_count >= vis_start && row_count < vis_end {
                            rows.push(cluster_header_row(summary));
                        }
                        row_count += 1;
                    }
                    if let Some(exp_lines) = expanded.get(&(file_index, above_target)) {
                        let exp_range =
                            expanded_context_window(&hunks, hunk_count, exp_lines.len());
                        for (i, line) in exp_lines.iter().enumerate() {
                            expanded_context_cursor_map.insert(row_count, above_target);
                            if row_count >= vis_start && row_count < vis_end {
                                let old_line = exp_range
                                    .as_ref()
                                    .map(|range| range.old_start + i)
                                    .unwrap_or(i + 1);
                                let new_line = exp_range
                                    .as_ref()
                                    .map(|range| range.new_start + i)
                                    .unwrap_or(i + 1);
                                rows.push(expanded_context_row(line, old_line, new_line));
                            }
                            while cursor_targets.len() <= row_count {
                                cursor_targets.push(CommentTarget::None);
                                reaction_targets.push(None);
                            }
                            while moved_targets.len() <= row_count {
                                moved_targets.push(None);
                            }
                            row_count += 1;
                        }
                    }
                    hunk_count += 1;
                    hunk_header_cursor_map.insert(row_count, hunk_count - 1);
                    context_expand_cursor_map.insert(row_count, above_target);
                    fold_anchor_cursor_map.insert(
                        row_count,
                        (aline.diff_idx, row_count.saturating_sub(vis_start)),
                    );
                    if row_count >= vis_start && row_count < vis_end {
                        let header_badge = hunk_review_hints.get(hunk_count - 1).copied().flatten();
                        let hidden_gap =
                            remaining_hidden_gap(&hunks, expanded, file_index, hunk_count - 1);
                        rows.push(SideBySideRow {
                            left: SideCell::HunkHeader(
                                aline.content.clone(),
                                bc.clone(),
                                header_badge,
                                hidden_gap,
                            ),
                            right: SideCell::HunkHeader(
                                aline.content.clone(),
                                bc,
                                header_badge,
                                hidden_gap,
                            ),
                            left_line_no: None,
                            right_line_no: None,
                            left_diff_idx: None,
                            right_diff_idx: None,
                            left_importance: LineImportance::High,
                            right_importance: LineImportance::High,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    row_count += 1;
                    current_hunk_body_start = Some(row_count);
                    current_hunk_first_code = None;
                    current_hunk_last_code = None;
                }
                AnnotatedLineKind::Context => {
                    if let Some(&run_start) = density_expanded_line_to_start.get(&line_idx) {
                        density_fold_cursor_map.insert(row_count, (file_index, run_start));
                    }
                    if let Some(&run_start) = adaptive_expanded_line_to_start.get(&line_idx) {
                        adaptive_fold_cursor_map.insert(row_count, (file_index, run_start));
                    }
                    current_hunk_first_code.get_or_insert(row_count);
                    current_hunk_last_code = Some(row_count);
                    if row_count >= vis_start && row_count < vis_end {
                        let ctx = aline.content.clone();
                        rows.push(SideBySideRow {
                            left: SideCell::Context(ctx.clone()),
                            right: SideCell::Context(ctx),
                            left_line_no: aline.old_line,
                            right_line_no: aline.new_line,
                            left_diff_idx: Some(aline.diff_idx),
                            right_diff_idx: Some(aline.diff_idx),
                            left_importance: LineImportance::High,
                            right_importance: LineImportance::High,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    while cursor_targets.len() <= row_count {
                        cursor_targets.push(CommentTarget::None);
                        reaction_targets.push(None);
                    }
                    if let Some(line) = aline.new_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    left_cursor_targets.resize(row_count + 1, CommentTarget::None);
                    if let Some(line) = aline.old_line {
                        left_cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    diff_line_cursor_map.insert(aline.diff_idx, row_count);
                    row_count += 1;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        aline.diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
                AnnotatedLineKind::Header => {
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(SideBySideRow {
                            left: SideCell::Header(aline.content.clone()),
                            right: SideCell::Empty,
                            left_line_no: None,
                            right_line_no: None,
                            left_diff_idx: Some(aline.diff_idx),
                            right_diff_idx: None,
                            left_importance: LineImportance::High,
                            right_importance: LineImportance::High,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    row_count += 1;
                }
                AnnotatedLineKind::Added => {
                    push_moved_block_header(
                        &mut rows,
                        &mut row_count,
                        &mut moved_targets,
                        vis_start,
                        vis_end,
                        input.moved_code,
                        input.files,
                        file_index,
                        &file_path,
                        aline.diff_idx,
                        aline.kind,
                    );
                    // Standalone added line (not in a paired block)
                    current_hunk_first_code.get_or_insert(row_count);
                    current_hunk_last_code = Some(row_count);
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(SideBySideRow {
                            left: SideCell::Empty,
                            right: SideCell::Added(aline.content.clone(), None),
                            left_line_no: None,
                            right_line_no: aline.new_line,
                            left_diff_idx: None,
                            right_diff_idx: Some(aline.diff_idx),
                            left_importance: LineImportance::High,
                            right_importance: aline.importance,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    while cursor_targets.len() <= row_count {
                        cursor_targets.push(CommentTarget::None);
                        reaction_targets.push(None);
                    }
                    while moved_targets.len() <= row_count {
                        moved_targets.push(None);
                    }
                    if let Some(line) = aline.new_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    diff_line_cursor_map.insert(aline.diff_idx, row_count);
                    if let Some(partner) = input.moved_code.partner(file_index, aline.diff_idx) {
                        moved_targets[row_count] = Some(MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                    }
                    row_count += 1;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        aline.diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
                AnnotatedLineKind::Removed => {
                    push_moved_block_header(
                        &mut rows,
                        &mut row_count,
                        &mut moved_targets,
                        vis_start,
                        vis_end,
                        input.moved_code,
                        input.files,
                        file_index,
                        &file_path,
                        aline.diff_idx,
                        aline.kind,
                    );
                    // Should not happen: all removed lines are in paired blocks
                    // But handle gracefully just in case
                    current_hunk_first_code.get_or_insert(row_count);
                    current_hunk_last_code = Some(row_count);
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(SideBySideRow {
                            left: SideCell::Removed(aline.content.clone(), None),
                            right: SideCell::Empty,
                            left_line_no: aline.old_line,
                            right_line_no: None,
                            left_diff_idx: Some(aline.diff_idx),
                            right_diff_idx: None,
                            left_importance: aline.importance,
                            right_importance: LineImportance::High,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    while cursor_targets.len() <= row_count {
                        cursor_targets.push(CommentTarget::None);
                        reaction_targets.push(None);
                    }
                    while moved_targets.len() <= row_count {
                        moved_targets.push(None);
                    }
                    if let Some(line) = aline.old_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    left_cursor_targets.resize(row_count + 1, CommentTarget::None);
                    left_cursor_targets[row_count] = cursor_targets[row_count].clone();
                    diff_line_cursor_map.insert(aline.diff_idx, row_count);
                    if let Some(partner) = input.moved_code.partner(file_index, aline.diff_idx) {
                        moved_targets[row_count] = Some(MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                    }
                    row_count += 1;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        aline.diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
            }
            line_idx += 1;
        }
    }

    if hunk_count > 0 {
        let last_hunk = hunk_count - 1;
        if let Some(body_start) = current_hunk_body_start.take() {
            record_hunk_body_expand_targets(
                &mut context_expand_cursor_map,
                last_hunk,
                body_start,
                row_count,
                current_hunk_first_code.take(),
                current_hunk_last_code.take(),
            );
        }
        let tail_target = ContextExpandTarget::below(last_hunk);
        if let Some(exp_lines) = expanded.get(&(file_index, tail_target)) {
            let exp_range = below_context_window(&hunks, last_hunk, exp_lines.len());
            for (i, line) in exp_lines.iter().enumerate() {
                expanded_context_cursor_map.insert(row_count, tail_target);
                if row_count >= vis_start && row_count < vis_end {
                    let old_line = exp_range
                        .as_ref()
                        .map(|range| range.old_start + i)
                        .unwrap_or(i + 1);
                    let new_line = exp_range
                        .as_ref()
                        .map(|range| range.new_start + i)
                        .unwrap_or(i + 1);
                    rows.push(expanded_context_row(line, old_line, new_line));
                }
                while cursor_targets.len() <= row_count {
                    cursor_targets.push(CommentTarget::None);
                    reaction_targets.push(None);
                }
                while moved_targets.len() <= row_count {
                    moved_targets.push(None);
                }
                row_count += 1;
            }
        }
    }

    cursor_targets.truncate(row_count);
    left_cursor_targets.resize(row_count, CommentTarget::None);
    reaction_targets.truncate(row_count);
    moved_targets.truncate(row_count);
    let maps = DiffCursorMaps {
        hunk_header: Arc::new(hunk_header_cursor_map),
        context_expand: Arc::new(context_expand_cursor_map),
        expanded_context: Arc::new(expanded_context_cursor_map),
        density_fold: Arc::new(density_fold_cursor_map),
        adaptive_fold: Arc::new(adaptive_fold_cursor_map),
        fold_anchor: Arc::new(fold_anchor_cursor_map),
        indent_fold: Arc::new(indent_fold_cursor_map),
        fold_preview: Arc::new(fold_preview_cursor_map),
        comments: Arc::new(cursor_targets),
        left_comments: Arc::new(left_cursor_targets),
        reactions: Arc::new(reaction_targets),
        moved: Arc::new(moved_targets),
        diff_lines: Arc::new(diff_line_cursor_map),
        cluster_rows: Arc::new(cluster_cursor_rows),
    };
    if let Some(wrap_width) = input.code_wrap_width
        && vis_start == 0
        && vis_end == usize::MAX
    {
        return expand_side_rows_for_wrap(rows, maps, wrap_width);
    }
    (rows, row_count, maps)
}

pub(super) fn expand_side_rows_for_wrap(
    rows: Vec<SideBySideRow>,
    maps: DiffCursorMaps,
    wrap_width: usize,
) -> (Vec<SideBySideRow>, usize, DiffCursorMaps) {
    let mut expanded_rows = Vec::with_capacity(rows.len());
    let mut old_to_new: Vec<(usize, usize)> = Vec::with_capacity(rows.len());

    let mut comments = Vec::with_capacity(maps.comments.len());
    let mut left_comments = Vec::with_capacity(maps.left_comments.len());
    let mut reactions = Vec::with_capacity(maps.reactions.len());
    let mut moved = Vec::with_capacity(maps.moved.len());

    for (old_idx, row) in rows.into_iter().enumerate() {
        let left_count =
            side_cell_content(&row.left).map_or(1, |s| wrapped_code_row_count(s, wrap_width));
        let right_count =
            side_cell_content(&row.right).map_or(1, |s| wrapped_code_row_count(s, wrap_width));
        let visual_count = left_count.max(right_count).max(1);
        let new_start = expanded_rows.len();
        old_to_new.push((new_start, visual_count));

        let c_target = maps
            .comments
            .get(old_idx)
            .cloned()
            .unwrap_or(CommentTarget::None);
        let lc_target = maps
            .left_comments
            .get(old_idx)
            .cloned()
            .unwrap_or(CommentTarget::None);
        let r_target = maps.reactions.get(old_idx).cloned().flatten();
        let m_target = maps.moved.get(old_idx).copied().flatten();

        for k in 0..visual_count {
            if k == 0 {
                expanded_rows.push(row.clone());
            } else {
                let mut cont = row.clone();
                cont.wrap_offset = k;
                cont.left_line_no = None;
                cont.right_line_no = None;
                expanded_rows.push(cont);
            }
            comments.push(c_target.clone());
            left_comments.push(lc_target.clone());
            reactions.push(r_target.clone());
            moved.push(m_target);
        }
    }

    fn remap_row_map<V: Copy>(
        orig: &HashMap<usize, V>,
        old_to_new: &[(usize, usize)],
    ) -> HashMap<usize, V> {
        let mut out = HashMap::with_capacity(orig.len());
        for (&old_row, &val) in orig {
            if let Some(&(start, count)) = old_to_new.get(old_row) {
                for r in start..start + count {
                    out.insert(r, val);
                }
            }
        }
        out
    }

    let diff_lines: HashMap<usize, usize> = maps
        .diff_lines
        .iter()
        .filter_map(|(&diff_idx, &old_row)| {
            old_to_new
                .get(old_row)
                .map(|&(new_start, _)| (diff_idx, new_start))
        })
        .collect();
    let cluster_rows: Vec<usize> = maps
        .cluster_rows
        .iter()
        .filter_map(|&old_row| old_to_new.get(old_row).map(|&(new_start, _)| new_start))
        .collect();

    let total = expanded_rows.len();
    let new_maps = DiffCursorMaps {
        hunk_header: Arc::new(remap_row_map(&maps.hunk_header, &old_to_new)),
        context_expand: Arc::new(remap_row_map(&maps.context_expand, &old_to_new)),
        expanded_context: Arc::new(remap_row_map(&maps.expanded_context, &old_to_new)),
        density_fold: Arc::new(remap_row_map(&maps.density_fold, &old_to_new)),
        adaptive_fold: Arc::new(remap_row_map(&maps.adaptive_fold, &old_to_new)),
        fold_anchor: Arc::new(remap_row_map(&maps.fold_anchor, &old_to_new)),
        indent_fold: Arc::new(remap_row_map(&maps.indent_fold, &old_to_new)),
        fold_preview: Arc::new(remap_row_map(&maps.fold_preview, &old_to_new)),
        comments: Arc::new(comments),
        left_comments: Arc::new(left_comments),
        reactions: Arc::new(reactions),
        moved: Arc::new(moved),
        diff_lines: Arc::new(diff_lines),
        cluster_rows: Arc::new(cluster_rows),
    };
    (expanded_rows, total, new_maps)
}

#[cfg(test)]
pub(in super::super) fn build_side_by_side_from_annotated(
    annotated: &AnnotatedDiff,
    threads_slice: &[CommentThread],
    pending_slice: &[PendingReviewComment],
    vis_start: usize,
    vis_end: usize,
    app: &App,
    hunk_breadcrumbs: &[Option<String>],
) -> (Vec<SideBySideRow>, usize) {
    build_side_by_side_from_annotated_with_wrap(
        annotated,
        threads_slice,
        pending_slice,
        vis_start,
        vis_end,
        app,
        hunk_breadcrumbs,
        80,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_side_by_side_from_annotated_with_wrap(
    annotated: &AnnotatedDiff,
    threads_slice: &[CommentThread],
    pending_slice: &[PendingReviewComment],
    vis_start: usize,
    vis_end: usize,
    app: &App,
    hunk_breadcrumbs: &[Option<String>],
    comment_wrap_width: usize,
    code_wrap_width: Option<usize>,
) -> (Vec<SideBySideRow>, usize) {
    let input = SideLayoutInput {
        files: app.diff_files(),
        file_index: app.diff_file_index(),
        comments_version: app.comments_version(),
        syntax_ctx: (app.syntax_set(), app.theme()),
        ignore_whitespace: app.diff_ignore_whitespace(),
        expanded_ranges: app.expanded_ranges(),
        adaptive_fold_expanded: app.adaptive_fold_expanded(),
        density_mode: app.density_mode(),
        density_fold_expanded: app.density_fold_expanded(),
        indent_fold_expanded: app.indent_fold_expanded(),
        moved_code: app.moved_code(),
        comment_wrap_width,
        code_wrap_width,
        lockfile_raw_mode: app.lockfile_raw_mode(),
    };
    let (rows, row_count, maps) = build_side_by_side_layout(
        annotated,
        threads_slice,
        pending_slice,
        vis_start,
        vis_end,
        &input,
        hunk_breadcrumbs,
    );
    app.restore_diff_cursor_maps(&maps);
    (rows, row_count)
}
