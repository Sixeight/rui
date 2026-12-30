use super::*;
use crate::types::{CommentThreadPresentation as _, PendingReviewCommentPresentation as _};

impl App {
    pub(super) fn diff_item_walk(&self) -> Arc<Vec<DiffItemKind>> {
        {
            let cache = self.cached_diff_items.borrow();
            if let Some((fi, fv, cv, ref items)) = *cache
                && fi == self.diff_file_index
                && fv == self.versions.files()
                && cv == self.versions.comments()
            {
                return Arc::clone(items);
            }
        }

        let items = Arc::new(self.compute_diff_item_walk());
        *self.cached_diff_items.borrow_mut() = Some((
            self.diff_file_index,
            self.versions.files(),
            self.versions.comments(),
            Arc::clone(&items),
        ));
        items
    }

    fn compute_diff_item_walk(&self) -> Vec<DiffItemKind> {
        let Some(file) = self.diff_files().get(self.diff_file_index) else {
            return Vec::new();
        };
        let hunks = self.effective_hunks(&file.hunks);
        let mut items = Vec::new();

        for item in walk_diff(&hunks) {
            match item.kind {
                DiffWalkKind::HunkHeader => {
                    items.push(DiffItemKind::HunkHeader);
                }
                DiffWalkKind::Line(dl) => {
                    items.push(DiffItemKind::DiffLine);

                    if self.show_line_comments
                        && let Some(threads) = self.diff_comments.get(&file.path)
                    {
                        for thread in self.visible_threads(threads) {
                            if thread_matches_line(thread, dl, item.old_line, item.new_line) {
                                items.push(DiffItemKind::CommentStart);
                                for _ in 1..thread.display_lines() + 2 {
                                    items.push(DiffItemKind::CommentBody);
                                }
                            }
                        }
                    }

                    if self.review.reviewing {
                        for pending in &self.review.pending_comments {
                            if pending.path == file.path
                                && pending_matches_line(pending, dl, item.old_line, item.new_line)
                            {
                                items.push(DiffItemKind::PendingCommentStart);
                                for _ in 1..pending.display_lines() {
                                    items.push(DiffItemKind::PendingCommentBody);
                                }
                            }
                        }
                    }
                }
            }
        }
        items
    }

    pub(super) fn comment_positions(&self) -> Vec<usize> {
        let items = self.diff_item_walk();
        items
            .iter()
            .enumerate()
            .filter(|(_, kind)| matches!(kind, DiffItemKind::CommentStart))
            .map(|(i, _)| i)
            .collect()
    }

    pub(super) fn hunk_header_positions(&self) -> Vec<usize> {
        let mut positions: Vec<usize> = self
            .cursor_maps
            .borrow()
            .hunk_header
            .keys()
            .copied()
            .collect();
        if !positions.is_empty() {
            positions.sort_unstable();
            return positions;
        }

        let items = self.diff_item_walk();
        items
            .iter()
            .enumerate()
            .filter(|(_, kind)| matches!(kind, DiffItemKind::HunkHeader))
            .map(|(i, _)| i)
            .collect()
    }

    pub(super) fn important_change_positions(&self) -> Vec<usize> {
        use crate::pipeline::annotate::is_low_importance_content;

        let items = self.diff_item_walk();
        let file = match self.diff_files().get(self.diff_file_index) {
            Some(file) => file,
            None => return Vec::new(),
        };
        let hunks = self.effective_hunks(&file.hunks);
        let mut positions = Vec::new();
        let mut walk_iter = crate::types::walk_diff(&hunks);
        for (idx, kind) in items.iter().enumerate() {
            if matches!(kind, DiffItemKind::DiffLine) {
                if let Some(item) = walk_iter.next() {
                    match item.kind {
                        crate::types::DiffWalkKind::Line(dl) => {
                            let content = match dl {
                                crate::types::DiffLine::Added(s)
                                | crate::types::DiffLine::Removed(s) => Some(s.as_str()),
                                _ => None,
                            };
                            if let Some(content) = content
                                && !is_low_importance_content(content)
                            {
                                positions.push(idx);
                            }
                        }
                        crate::types::DiffWalkKind::HunkHeader => {}
                    }
                }
            } else if matches!(kind, DiffItemKind::HunkHeader) {
                walk_iter.next();
            }
        }
        positions
    }

    pub(super) fn resolve_pending_comment_index(&self) -> Option<usize> {
        if !self.review.reviewing || self.review.pending_comments.is_empty() {
            return None;
        }
        let file = self.diff_files().get(self.diff_file_index)?;
        let hunks = self.effective_hunks(&file.hunks);
        let scroll = self.diff_cursor;
        let mut item_idx: usize = 0;

        if self.show_line_comments
            && let Some(threads) = self.diff_comments.get(&file.path)
        {
            for thread in self.visible_threads(threads) {
                if thread.line.is_none() && thread.original_line.is_none() {
                    item_idx += thread.display_lines() + 2;
                }
            }
        }
        for (pending_index, pending) in self.review.pending_comments.iter().enumerate() {
            if pending.path == file.path && pending.line.is_none() && pending.in_reply_to.is_none()
            {
                let pending_lines = pending.display_lines();
                if scroll >= item_idx && scroll < item_idx + pending_lines {
                    return Some(pending_index);
                }
                item_idx += pending_lines;
            }
        }

        for item in walk_diff(&hunks) {
            match item.kind {
                DiffWalkKind::HunkHeader => {
                    item_idx += 1;
                }
                DiffWalkKind::Line(dl) => {
                    item_idx += 1;

                    if self.show_line_comments
                        && let Some(threads) = self.diff_comments.get(&file.path)
                    {
                        for thread in self.visible_threads(threads) {
                            if thread_matches_line(thread, dl, item.old_line, item.new_line) {
                                item_idx += thread.display_lines() + 2;
                            }
                        }
                    }

                    for (pending_index, pending) in self.review.pending_comments.iter().enumerate()
                    {
                        if pending.path != file.path {
                            continue;
                        }
                        if pending_matches_line(pending, dl, item.old_line, item.new_line) {
                            let pending_lines = pending.display_lines();
                            if scroll >= item_idx && scroll < item_idx + pending_lines {
                                return Some(pending_index);
                            }
                            item_idx += pending_lines;
                        }
                    }
                }
            }
        }

        None
    }

    pub(super) fn start_comment_editing(&mut self) {
        if let Some(key) = comment_draft_key(&self.comment_target)
            && let Some(draft) = self.review.take_draft(&key)
        {
            textarea_set(&mut self.comment, &draft);
            return;
        }
        let prefix = &self.config.review.default_comment_prefix;
        if !prefix.is_empty() {
            textarea_set(&mut self.comment, &format!("{prefix} "));
        } else {
            self.comment = TextArea::default();
        }
    }

    pub(super) fn resolve_comment_target(&self) -> Option<CommentTarget> {
        self.resolve_comment_target_at(self.diff_cursor)
    }

    pub(super) fn resolve_selection_or_cursor_target(&self) -> Option<CommentTarget> {
        match self.comment_selection_anchor {
            Some(anchor) => self.resolve_range_comment_target(anchor, self.diff_cursor),
            None => self.resolve_comment_target(),
        }
    }

    pub(super) fn resolve_left_comment_target(&self) -> Option<CommentTarget> {
        self.resolve_left_comment_target_at(self.diff_cursor)
    }

    pub(super) fn resolve_reaction_target_at_cursor(&self) -> Option<crate::types::ReactionTarget> {
        self.cursor_reaction_target_at(self.diff_cursor)
    }

    pub(super) fn resolve_range_comment_target(
        &self,
        anchor: usize,
        cursor: usize,
    ) -> Option<CommentTarget> {
        self.resolve_range_comment_target_for_side(anchor, cursor, false)
    }

    pub(super) fn resolve_left_range_comment_target(
        &self,
        anchor: usize,
        cursor: usize,
    ) -> Option<CommentTarget> {
        self.resolve_range_comment_target_for_side(anchor, cursor, true)
    }

    fn resolve_range_comment_target_for_side(
        &self,
        anchor: usize,
        cursor: usize,
        left: bool,
    ) -> Option<CommentTarget> {
        let start = anchor.min(cursor);
        let end = anchor.max(cursor);
        let resolve = |cursor| {
            if left {
                self.resolve_left_comment_target_at(cursor)
            } else {
                self.resolve_comment_target_at(cursor)
            }
        };
        let start_target = resolve(start)?;
        let end_target = resolve(end)?;
        match (&start_target, &end_target) {
            (
                CommentTarget::Line {
                    path: p1,
                    side: s1,
                    line: l1,
                    ..
                },
                CommentTarget::Line {
                    path: p2,
                    side: s2,
                    line: l2,
                    ..
                },
            ) if p1 == p2 && s1 == s2 && l1 != l2 => {
                let (start_line, end_line) = if l1 < l2 { (*l1, *l2) } else { (*l2, *l1) };
                Some(CommentTarget::Line {
                    path: p1.clone(),
                    line: end_line,
                    side: s1.clone(),
                    start_line: Some(start_line),
                    start_side: Some(s1.clone()),
                })
            }
            _ => resolve(cursor),
        }
    }

    pub(super) fn resolve_comment_target_at(&self, target_cursor: usize) -> Option<CommentTarget> {
        match self.cursor_comment_target_at(target_cursor) {
            CommentTarget::None => None,
            target => Some(target),
        }
    }

    fn resolve_left_comment_target_at(&self, target_cursor: usize) -> Option<CommentTarget> {
        match self.cursor_left_comment_target_at(target_cursor) {
            CommentTarget::None => None,
            target => Some(target),
        }
    }

    pub(super) fn visible_threads<'a>(
        &self,
        threads: &'a [CommentThread],
    ) -> impl Iterator<Item = &'a CommentThread> {
        let hide = self.hide_resolved_comments;
        threads
            .iter()
            .filter(move |thread| !hide || (!thread.is_resolved && !thread.is_outdated))
    }

    pub(super) fn cursor_line_permalink(&self) -> Option<String> {
        let Screen::Review(idx) = self.screen else {
            return None;
        };
        let pr = self.pull_requests.get(idx)?;

        let target = self.resolve_selection_or_cursor_target()?;

        let (path, line, side, start_line) = match target {
            CommentTarget::Line {
                path,
                line,
                side,
                start_line,
                ..
            } => (path, line, side, start_line),
            _ => return None,
        };

        let sha = if side == "LEFT" {
            self.base_sha.as_deref()?
        } else {
            self.review.head_sha.as_deref()?
        };

        let fragment = match start_line {
            Some(start) => format!("L{start}-L{line}"),
            None => format!("L{line}"),
        };

        Some(format!(
            "https://github.com/{}/{}/blob/{}/{}#{}",
            pr.owner, pr.repo, sha, path, fragment,
        ))
    }

    pub(super) fn cursor_prompt_reference(&self) -> Option<String> {
        let target = self.resolve_selection_or_cursor_target()?;

        let (path, line, start_line) = match target {
            CommentTarget::Line {
                path,
                line,
                start_line,
                ..
            } => (path, line, start_line),
            _ => return None,
        };

        Some(match start_line {
            Some(start) => format!("{path}:{start}-{line}"),
            None => format!("{path}:{line}"),
        })
    }

    pub(super) fn cursor_copy_reference(&self) -> Option<String> {
        let has_selection = self.comment_selection_anchor.is_some();
        let target = self.resolve_selection_or_cursor_target()?;

        let (path, line, start_line) = match target {
            CommentTarget::Line {
                path,
                line,
                start_line,
                ..
            } => (path, line, start_line),
            _ => return None,
        };

        Some(match start_line {
            Some(start) => format!("{path}:{start}-{line}"),
            None if has_selection => format!("{path}:{line}"),
            None => path,
        })
    }

    /// Added/Removed line under the cursor, if any.
    pub(super) fn resolve_cursor_line_change(&self) -> Option<crate::line_commit::LineCommitQuery> {
        let target = self.resolve_comment_target()?;
        let CommentTarget::Line {
            path, line, side, ..
        } = target
        else {
            return None;
        };

        let (annotated, _) = self.get_or_compute_cached_annotation_bundle(self.diff_file_index)?;
        let want_right = side == "RIGHT";
        let aline = annotated.lines.iter().find(|a| {
            if want_right {
                a.new_line == Some(line)
                    && matches!(
                        a.kind,
                        crate::pipeline::types::AnnotatedLineKind::Added
                            | crate::pipeline::types::AnnotatedLineKind::Context
                    )
            } else {
                a.old_line == Some(line)
                    && matches!(
                        a.kind,
                        crate::pipeline::types::AnnotatedLineKind::Removed
                            | crate::pipeline::types::AnnotatedLineKind::Context
                    )
            }
        })?;

        match aline.kind {
            crate::pipeline::types::AnnotatedLineKind::Added => {
                Some(crate::line_commit::LineCommitQuery {
                    path,
                    added: true,
                    content: aline.content.clone(),
                    line,
                })
            }
            crate::pipeline::types::AnnotatedLineKind::Removed => {
                Some(crate::line_commit::LineCommitQuery {
                    path,
                    added: false,
                    content: aline.content.clone(),
                    line,
                })
            }
            _ => None,
        }
    }

    pub(super) fn request_line_commit_popup(&mut self) {
        if self.line_commit_loading {
            return;
        }
        if self.pr_commits.is_empty() {
            self.flash_message = Some(("No PR commits loaded".to_string(), self.tick_count + 25));
            return;
        }

        let Some(query) = self.resolve_cursor_line_change() else {
            self.flash_message = Some(("Not a changed line".to_string(), self.tick_count + 25));
            return;
        };

        if let CommitRange::Single(idx) = self.commit_range
            && let Some(commit) = self.pr_commits.get(idx).cloned()
        {
            self.line_commit = Some(commit);
            self.line_commit_popup_open = true;
            return;
        }

        self.line_commit = None;
        self.line_commit_popup_open = false;
        self.line_commit_query = Some(query);
        self.line_commit_loading = true;
        self.pending_action = Some(PendingAction::FetchLineCommit);
        self.flash_message = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunk_header_positions_prefers_rendered_cursor_map() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,1 +1,1 @@\n line1\n@@ -10,1 +10,1 @@\n line10",
            "modified",
        )];
        app.set_hunk_header_cursor_map(HashMap::from([(0, 0), (3, 1)]));

        assert_eq!(app.hunk_header_positions(), vec![0, 3]);
    }

    /// The item walk is derived from the hunks, so a reload that replaces the
    /// diff (local checkout, `r`) must invalidate it. Those paths bump
    /// `file_version` only.
    #[test]
    fn diff_item_walk_invalidated_by_file_version() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,1 +1,1 @@\n-a\n+b",
            "modified",
        )];
        let before = app.diff_item_walk().len();

        app.diff_files = vec![DiffFile::from_patch(
            "src/sample.rs",
            "@@ -1,3 +1,3 @@\n-a\n-b\n-c\n+d\n+e\n+f",
            "modified",
        )];
        app.versions.bump_files();

        assert_ne!(before, app.diff_item_walk().len());
    }

    #[test]
    fn left_range_comment_uses_left_targets() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_cursor_left_comment_targets(vec![
            CommentTarget::Line {
                path: "src/sample.rs".into(),
                line: 7,
                side: "LEFT".into(),
                start_line: None,
                start_side: None,
            },
            CommentTarget::Line {
                path: "src/sample.rs".into(),
                line: 9,
                side: "LEFT".into(),
                start_line: None,
                start_side: None,
            },
        ]);

        assert_eq!(
            app.resolve_left_range_comment_target(0, 1),
            Some(CommentTarget::Line {
                path: "src/sample.rs".into(),
                line: 9,
                side: "LEFT".into(),
                start_line: Some(7),
                start_side: Some("LEFT".into()),
            })
        );
    }
}
