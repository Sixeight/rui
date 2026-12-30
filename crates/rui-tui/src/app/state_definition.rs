use super::*;

use crossterm::event::{KeyCode, KeyEvent};

use crate::pipeline::types::AnnotatedLineKind;

/// How many rows the `gd` candidate popup will show before truncating.
const MAX_DEFINITION_CANDIDATES: usize = 20;

/// How far the fold fallback may travel, in diff lines.
///
/// Beyond this the landing spot has nothing to do with the definition, and
/// "moved to the nearest visible line" stops being a true statement.
const MAX_FOLD_FALLBACK_DISTANCE: usize = 40;

impl App {
    /// `gD` — inspect definition candidates (in-diff + workspace when available)
    /// without leaving the current diff row.
    pub(super) fn peek_definition_at_cursor(&mut self) {
        let mut candidates = self.definition_candidates_at_cursor(true);
        let found = candidates.len();
        if found > MAX_DEFINITION_CANDIDATES {
            candidates.truncate(MAX_DEFINITION_CANDIDATES);
            self.set_flash_message(format!(
                "{found} definitions; showing the first {MAX_DEFINITION_CANDIDATES}"
            ));
        }
        if candidates.is_empty() {
            self.set_flash_message("No definition in this diff".to_string());
            return;
        }
        self.code_nav.definition_selector_items = candidates;
        self.code_nav.definition_selector_index = 0;
        self.code_nav.definition_selector_open = true;
    }

    /// `gd` — jump to a definition of a symbol on the cursor line.
    ///
    /// Jumps immediately when a single in-diff definition matches. When the
    /// symbol is defined outside the diff in a local checkout/worktree, opens
    /// the inline peek popup so the reviewer can read it without leaving rui.
    pub(super) fn goto_definition_at_cursor(&mut self) {
        let mut candidates = self.definition_candidates_at_cursor(false);
        if candidates.is_empty() {
            candidates = self.definition_candidates_at_cursor(true);
        }
        let found = candidates.len();
        if found > MAX_DEFINITION_CANDIDATES {
            candidates.truncate(MAX_DEFINITION_CANDIDATES);
            self.set_flash_message(format!(
                "{found} definitions; showing the first {MAX_DEFINITION_CANDIDATES}"
            ));
        }

        match candidates.as_slice() {
            [] => self.set_flash_message("No definition in this diff".to_string()),
            [single] => match single.target {
                DefinitionTarget::Diff(target) => self.jump_to_diff_target(target),
                DefinitionTarget::Workspace { .. } => {
                    self.code_nav.definition_selector_items = candidates;
                    self.code_nav.definition_selector_index = 0;
                    self.code_nav.definition_selector_open = true;
                }
            },
            _ => {
                self.code_nav.definition_selector_items = candidates;
                self.code_nav.definition_selector_index = 0;
                self.code_nav.definition_selector_open = true;
            }
        }
    }

    /// Definitions for every compatible symbol usage on the cursor line.
    ///
    /// Ordered by usage position in the line, then same-file sites first,
    /// then diff order, followed by out-of-diff workspace hits when requested.
    fn definition_candidates_at_cursor(&self, include_workspace: bool) -> Vec<DefinitionCandidate> {
        let Some((path, content, cursor_diff_idx)) = self.cursor_source_line() else {
            return Vec::new();
        };
        let (cursor_line, cursor_new_line) = match self.resolve_comment_target() {
            Some(CommentTarget::Line { line, side, .. }) => {
                (Some(line), (side == "RIGHT").then_some(line))
            }
            _ => (None, None),
        };
        let files = self.diff_files();
        let current_file = self.diff_file_index;
        let Some(diff_file) = files.get(current_file) else {
            return Vec::new();
        };
        let source_root = self.related_source_root();
        let analyzer = self.pipeline_context.source_analyzer();
        let usages = crate::definition::cursor_line_usages(
            diff_file,
            self.diff_ignore_whitespace,
            cursor_diff_idx,
            cursor_new_line,
            &content,
            source_root.as_deref(),
            analyzer,
        );
        if usages.is_empty() {
            return Vec::new();
        }

        let index = self.definition_index();
        let mut out: Vec<DefinitionCandidate> = Vec::new();

        for usage in &usages {
            let Some(sites) = index.get(&usage.name) else {
                continue;
            };
            let mut sites: Vec<_> = sites
                .iter()
                .filter(|site| {
                    !(site.file_index == current_file && site.diff_idx == cursor_diff_idx)
                })
                .filter(|site| {
                    let Some(target_file) = files.get(site.file_index) else {
                        return false;
                    };
                    let def = crate::definition::resolve_definition_info(
                        files,
                        site,
                        &usage.name,
                        source_root.as_deref(),
                        analyzer,
                    );
                    crate::definition::is_usage_compatible_with_def(
                        &target_file.path,
                        &def,
                        &path,
                        usage,
                    )
                })
                .collect();
            sites.sort_by_key(|site| {
                (
                    site.file_index != current_file,
                    site.file_index,
                    site.diff_idx,
                )
            });

            for site in sites {
                if out.iter().any(|existing| {
                    matches!(
                        existing.target,
                        DefinitionTarget::Diff(t)
                            if t.file_index == site.file_index && t.diff_idx == site.diff_idx
                    )
                }) {
                    continue;
                }
                let Some(file) = files.get(site.file_index) else {
                    continue;
                };
                out.push(DefinitionCandidate {
                    symbol: usage.name.clone(),
                    kind: site.kind,
                    path: file.path.clone(),
                    new_line: site.new_line,
                    target: DefinitionTarget::Diff(MovedJumpTarget {
                        file_index: site.file_index,
                        diff_idx: site.diff_idx,
                    }),
                });
            }
        }

        if include_workspace
            && out.len() < MAX_DEFINITION_CANDIDATES
            && let Some(root) = source_root
        {
            let remaining = MAX_DEFINITION_CANDIDATES - out.len();
            let ws_hits = crate::definition::find_workspace_definitions_for_usages(
                &root,
                &path,
                &usages,
                remaining * 2,
                analyzer,
            );
            for hit in ws_hits {
                if out.len() >= MAX_DEFINITION_CANDIDATES {
                    break;
                }
                if hit.path == path && cursor_line == Some(hit.line) {
                    continue;
                }
                if out
                    .iter()
                    .any(|existing| existing.path == hit.path && existing.new_line == hit.line)
                {
                    continue;
                }
                out.push(DefinitionCandidate {
                    symbol: hit.name,
                    kind: hit.kind,
                    path: hit.path.clone(),
                    new_line: hit.line,
                    target: DefinitionTarget::Workspace {
                        path: hit.path,
                        line: hit.line,
                    },
                });
            }
        }

        out
    }

    /// Path, source text, and `diff_idx` of the line under the cursor.
    ///
    /// `pub(super)`: also used by `gr`'s candidate lookup.
    pub(super) fn cursor_source_line(&self) -> Option<(String, String, usize)> {
        let CommentTarget::Line {
            path, line, side, ..
        } = self.resolve_comment_target()?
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
                        AnnotatedLineKind::Added | AnnotatedLineKind::Context
                    )
            } else {
                a.old_line == Some(line)
                    && matches!(
                        a.kind,
                        AnnotatedLineKind::Removed | AnnotatedLineKind::Context
                    )
            }
        })?;

        Some((path, aline.content.clone(), aline.diff_idx))
    }

    pub(super) fn jump_to_diff_target(&mut self, target: MovedJumpTarget) {
        self.reveal_file_in_file_list(target.file_index);
        if target.file_index != self.diff_file_index
            || self.pr_panel_view != PrPanelView::None
            || self.focused_dir.is_some()
        {
            if self.pr_panel_view == PrPanelView::None && self.focused_dir.is_none() {
                self.push_jump_mark();
            }
            self.diff_file_index = target.file_index;
            self.pr_panel_view = PrPanelView::None;
            self.focused_dir = None;
            self.diff_h_scroll = 0;
            self.pending_diff_jump = Some((target, self.cluster_rows_generation.get()));
            self.set_diff_line_cursor_map(HashMap::new());
            self.reset_diff_scroll();
            self.request_bg_annotation(target.file_index);
            return;
        }

        // Only mark the origin once the landing spot is known: `go` should not
        // gain an entry for a jump that never happened.
        let Some(cursor) = self.landing_cursor_for(target.diff_idx) else {
            return;
        };
        self.push_jump_mark();
        self.place_diff_cursor(cursor);
    }

    /// Resolve a cross-file `gd`/`gr` jump once the target file has rendered.
    ///
    /// Unlike `resolve_pending_moved_jump`, this gives up after one render pass
    /// instead of waiting indefinitely: a target often sits on a context line
    /// that adaptive context or a density fold hides, and such a line never
    /// enters `diff_line_cursor_map`. A pending jump that can never resolve
    /// would otherwise fire on some later unrelated redraw.
    pub(super) fn resolve_pending_diff_jump(&mut self) -> bool {
        let Some((target, queued_generation)) = self.pending_diff_jump else {
            return false;
        };
        // The "Computing..." frame publishes empty rows; keep waiting for it.
        if self.is_annotation_computing(target.file_index) {
            return false;
        }
        if self.cluster_rows_generation.get() <= queued_generation {
            return false;
        }

        self.pending_diff_jump = None;
        if target.file_index != self.diff_file_index {
            return false;
        }
        self.land_on_diff_idx(target.diff_idx);
        true
    }

    fn land_on_diff_idx(&mut self, diff_idx: usize) {
        if let Some(cursor) = self.landing_cursor_for(diff_idx) {
            self.place_diff_cursor(cursor);
        }
    }

    /// The row to land on for `diff_idx`, or the nearest rendered row when the
    /// definition line itself is folded away. Flashes on both fallbacks.
    fn landing_cursor_for(&mut self, diff_idx: usize) -> Option<usize> {
        if let Some(cursor) = self.diff_cursor_for_diff_idx(diff_idx) {
            return Some(cursor);
        }
        match self.nearest_rendered_cursor(diff_idx) {
            Some(cursor) => {
                self.set_flash_message(
                    "Target line is folded; moved to the nearest visible line".to_string(),
                );
                Some(cursor)
            }
            None => {
                self.set_flash_message("Target line is not visible".to_string());
                None
            }
        }
    }

    fn place_diff_cursor(&mut self, cursor: usize) {
        self.diff_cursor = cursor;
        let visible = self.diff_viewport_height();
        if self.diff_cursor >= self.diff_scroll + visible {
            self.diff_scroll = self.diff_cursor + 1 - visible;
        }
        if self.diff_cursor < self.diff_scroll {
            self.diff_scroll = self.diff_cursor;
        }
    }

    pub(super) fn nearest_rendered_cursor(&self, diff_idx: usize) -> Option<usize> {
        self.cursor_maps
            .borrow()
            .diff_lines
            .iter()
            .filter(|(idx, _)| idx.abs_diff(diff_idx) <= MAX_FOLD_FALLBACK_DISTANCE)
            .min_by_key(|(idx, _)| idx.abs_diff(diff_idx))
            .map(|(_, cursor)| *cursor)
    }

    pub(super) fn handle_definition_selector_key(&mut self, key: KeyEvent) -> bool {
        let len = self.code_nav.definition_selector_items.len();
        if let Some(index) =
            self.popup_list_target(key, self.code_nav.definition_selector_index, len)
        {
            self.code_nav.definition_selector_index = index;
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.close_definition_selector();
            }
            KeyCode::Enter | KeyCode::Char('l') => {
                let target = self
                    .code_nav
                    .definition_selector_items
                    .get(self.code_nav.definition_selector_index)
                    .map(|item| item.target.clone());
                self.close_definition_selector();
                match target {
                    Some(DefinitionTarget::Diff(target)) => self.jump_to_diff_target(target),
                    Some(DefinitionTarget::Workspace { path, line }) => {
                        if let Some(root) = self.related_source_root() {
                            let full_path = root.join(&path);
                            if full_path.exists() {
                                self.editor_file_path = Some((full_path, line));
                            } else {
                                self.set_error_flash_message(format!("File not found: {path}"));
                            }
                        } else {
                            self.set_flash_message("No local checkout available".to_string());
                        }
                    }
                    None => {}
                }
            }
            _ => return false,
        }
        true
    }

    fn close_definition_selector(&mut self) {
        self.code_nav.definition_selector_open = false;
        self.code_nav.definition_selector_items.clear();
        self.code_nav.definition_selector_index = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::LocalRepo;
    use crate::types::DiffFile;

    /// diff_idx 0 header, 1 `fn target`, 2 blank, 3 removed, 4 added `target();`
    const PATCH: &str = "@@ -1,4 +1,4 @@\n fn target() {}\n \n-fn old() {}\n+    target();\n";

    fn app_with_cursor_on_call_site() -> App {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch("src/a.rs", PATCH, "modified")];
        app.diff_cursor = 4;
        app.set_cursor_comment_targets(
            (0..5)
                .map(|idx| {
                    if idx == 4 {
                        CommentTarget::Line {
                            path: "src/a.rs".to_string(),
                            line: 3,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        }
                    } else {
                        CommentTarget::None
                    }
                })
                .collect(),
        );
        app
    }

    #[test]
    fn jumps_to_a_definition_in_the_same_file_and_records_the_origin() {
        let mut app = app_with_cursor_on_call_site();
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (2, 2), (4, 4)]));

        app.goto_definition_at_cursor();

        assert_eq!(app.diff_cursor, 1);
        assert!(!app.code_nav.definition_selector_open);
        assert_eq!(app.jump_list.last(), Some(&(0, 4)));
    }

    /// Adaptive context and density folds keep a line out of the cursor map.
    /// Landing nowhere would be a silent no-op, so land next to it instead.
    #[test]
    fn falls_back_to_the_nearest_visible_line_when_the_definition_is_folded() {
        let mut app = app_with_cursor_on_call_site();
        app.set_diff_line_cursor_map(HashMap::from([(2, 2), (4, 4)]));

        app.goto_definition_at_cursor();

        assert_eq!(app.diff_cursor, 2);
        assert!(app.flash_message.is_some());
    }

    /// `diff_files()` also serves `commit_diff_files`, and switching PRs or
    /// commit ranges swaps the whole list. Every such path bumps `file_version`,
    /// so that is what the index is keyed on — a stale index would point
    /// `file_index` at another PR's files and jump somewhere plausible but wrong.
    #[test]
    fn index_is_rebuilt_when_the_file_list_is_replaced() {
        let mut app = app_with_cursor_on_call_site();
        assert!(app.definition_index().contains_key("target"));

        app.diff_files = vec![DiffFile::from_patch(
            "src/other.rs",
            "@@ -1,1 +1,1 @@\n fn different() {}\n",
            "modified",
        )];
        app.versions.bump_files();

        let index = app.definition_index();
        assert!(index.contains_key("different"));
        assert!(!index.contains_key("target"));
    }

    /// Landing far from the definition while claiming to be near it is worse
    /// than saying nothing was reachable.
    #[test]
    fn the_fold_fallback_refuses_to_travel_across_the_file() {
        let mut app = app_with_cursor_on_call_site();
        app.set_diff_line_cursor_map(HashMap::from([(900, 900)]));
        app.diff_cursor = 4;

        app.goto_definition_at_cursor();

        assert_eq!(app.diff_cursor, 4, "no row was near enough to land on");
        assert!(app.jump_list.is_empty(), "a jump that did not happen");
    }

    #[test]
    fn opens_the_picker_when_several_files_define_the_symbol() {
        let mut app = app_with_cursor_on_call_site();
        app.diff_files
            .push(DiffFile::from_patch("src/b.rs", PATCH, "modified"));
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (2, 2), (4, 4)]));

        app.goto_definition_at_cursor();

        assert!(app.code_nav.definition_selector_open);
        assert_eq!(app.code_nav.definition_selector_items.len(), 2);
        assert!(
            matches!(
                app.code_nav.definition_selector_items[0].target,
                DefinitionTarget::Diff(t) if t.file_index == 0
            ),
            "the file being read comes first"
        );
        assert_eq!(app.code_nav.definition_selector_items[0].symbol, "target");
    }

    #[test]
    fn gd_peeks_workspace_definition_when_not_in_diff() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("helper.rs"),
            "pub fn external_helper() -> usize {\n    42\n}\n",
        )
        .unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["add", "src/helper.rs"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );

        let mut app = app_with_cursor_on_call_site();
        app.local_mode = true;
        app.local_repo.root = dir.path().to_path_buf();
        app.diff_files = vec![DiffFile::from_patch(
            "src/a.rs",
            "@@ -1,4 +1,4 @@\n let x = 1;\n \n-fn old() {}\n+    external_helper();\n",
            "modified",
        )];
        app.set_diff_line_cursor_map(HashMap::from([(4, 4)]));

        app.goto_definition_at_cursor();

        assert!(app.code_nav.definition_selector_open);
        assert_eq!(app.code_nav.definition_selector_items.len(), 1);
        assert_eq!(
            app.code_nav.definition_selector_items[0].target,
            DefinitionTarget::Workspace {
                path: "src/helper.rs".to_string(),
                line: 1,
            }
        );
        let preview = app.definition_code_preview(&app.code_nav.definition_selector_items[0], 3);
        assert!(
            preview
                .iter()
                .any(|line| line.is_target && line.content.contains("external_helper"))
        );
    }

    #[test]
    fn peek_opens_the_picker_for_a_single_definition_without_jumping() {
        let mut app = app_with_cursor_on_call_site();
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (4, 4)]));

        app.peek_definition_at_cursor();

        assert!(app.code_nav.definition_selector_open);
        assert_eq!(app.code_nav.definition_selector_items.len(), 1);
        assert_eq!(app.diff_cursor, 4);
        assert!(app.jump_list.is_empty());
    }

    #[test]
    fn reports_when_nothing_in_the_diff_defines_the_symbol() {
        let mut app = app_with_cursor_on_call_site();
        app.diff_files = vec![DiffFile::from_patch(
            "src/a.rs",
            "@@ -1,4 +1,4 @@\n let x = 1;\n \n-fn old() {}\n+    target();\n",
            "modified",
        )];
        app.set_diff_line_cursor_map(HashMap::from([(4, 4)]));

        app.goto_definition_at_cursor();

        assert_eq!(app.diff_cursor, 4);
        assert!(!app.code_nav.definition_selector_open);
        assert!(app.flash_message.is_some());
    }

    /// A folded definition in another file can never resolve. Give up after the
    /// target file has rendered rather than leaving a target that fires later.
    #[test]
    fn cross_file_jump_stops_pending_once_the_target_file_has_rendered() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
        ];
        app.diff_file_index = 1;
        app.pending_diff_jump = Some((
            MovedJumpTarget {
                file_index: 1,
                diff_idx: 7,
            },
            app.cluster_rows_generation.get(),
        ));

        assert!(!app.resolve_pending_diff_jump(), "nothing has rendered yet");
        assert!(app.pending_diff_jump.is_some());

        app.set_cluster_cursor_rows(Vec::new());
        app.resolve_pending_diff_jump();

        assert!(app.pending_diff_jump.is_none());
    }

    #[test]
    fn cross_file_jump_lands_once_the_target_file_publishes_its_cursor_map() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.rs", "modified"),
        ];
        app.diff_file_index = 1;
        app.pending_diff_jump = Some((
            MovedJumpTarget {
                file_index: 1,
                diff_idx: 7,
            },
            app.cluster_rows_generation.get(),
        ));
        app.set_diff_line_cursor_map(HashMap::from([(7, 3)]));
        app.set_cluster_cursor_rows(Vec::new());

        assert!(app.resolve_pending_diff_jump());
        assert_eq!(app.diff_cursor, 3);
        assert!(app.pending_diff_jump.is_none());
    }

    #[test]
    fn gd_ignores_comments_strings_field_access_and_cross_language_definitions() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let rs_patch = "\
@@ -1,2 +1,7 @@
 fn target() {}
+    // target in comment
+    let msg = \"target\";
+    let x = item.target;
+    let y = item.target();
+    Foo { target: 1 };
";
        let ts_patch = "@@ -0,0 +1,2 @@\n+export function cross_lang() {}\n";
        app.diff_files = vec![
            DiffFile::from_patch("src/a.rs", rs_patch, "modified"),
            DiffFile::from_patch("web/a.ts", ts_patch, "added"),
        ];

        for (cursor, line) in [(2, 2), (3, 3), (4, 4), (5, 5), (6, 6)] {
            app.diff_cursor = cursor;
            app.set_cursor_comment_targets(
                (0..=6)
                    .map(|idx| {
                        if idx == cursor {
                            CommentTarget::Line {
                                path: "src/a.rs".to_string(),
                                line,
                                side: "RIGHT".to_string(),
                                start_line: None,
                                start_side: None,
                            }
                        } else {
                            CommentTarget::None
                        }
                    })
                    .collect(),
            );
            app.set_diff_line_cursor_map(HashMap::from([(1, 1), (cursor, cursor)]));
            app.code_nav.definition_selector_open = false;
            app.goto_definition_at_cursor();
            assert_eq!(
                app.diff_cursor, cursor,
                "line {line} must not jump to free fn target()"
            );
            assert!(
                !app.code_nav.definition_selector_open,
                "line {line} must not open picker for free fn target()"
            );
        }

        // Cross-language: Rust calling cross_lang() must not jump to web/a.ts
        app.diff_files[0] = DiffFile::from_patch(
            "src/a.rs",
            "@@ -0,0 +1,1 @@\n+    cross_lang();\n",
            "modified",
        );
        app.versions.bump_files();
        app.diff_cursor = 1;
        app.set_cursor_comment_targets(vec![
            CommentTarget::None,
            CommentTarget::Line {
                path: "src/a.rs".to_string(),
                line: 1,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
        ]);
        app.set_diff_line_cursor_map(HashMap::from([(1, 1)]));
        app.goto_definition_at_cursor();
        assert_eq!(app.diff_file_index, 0);
        assert!(!app.code_nav.definition_selector_open);
    }

    #[test]
    fn gd_matches_qualified_associated_fn_owner_only() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch_a = "\
@@ -0,0 +1,5 @@
+impl Foo {
+    pub fn build() -> Self { Foo }
+}
+fn caller() {
+    let _ = Foo::build();
";
        let patch_b = "\
@@ -0,0 +1,3 @@
+impl Bar {
+    pub fn build() -> Self { Bar }
+}
";
        app.diff_files = vec![
            DiffFile::from_patch("src/a.rs", patch_a, "added"),
            DiffFile::from_patch("src/b.rs", patch_b, "added"),
        ];
        app.diff_cursor = 5;
        app.set_cursor_comment_targets(
            (0..=5)
                .map(|idx| {
                    if idx == 5 {
                        CommentTarget::Line {
                            path: "src/a.rs".to_string(),
                            line: 5,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        }
                    } else {
                        CommentTarget::None
                    }
                })
                .collect(),
        );
        app.set_diff_line_cursor_map(HashMap::from([(2, 2), (5, 5)]));

        app.goto_definition_at_cursor();

        assert!(
            !app.code_nav.definition_selector_open,
            "should jump uniquely to Foo::build"
        );
        assert_eq!(app.diff_file_index, 0);
        assert_eq!(app.diff_cursor, 2);
    }

    #[test]
    fn gd_with_tree_sitter_ignores_shadowed_local_parameter_and_filters_workspace_owner() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let a_source = "\
pub fn target() {}

fn caller(target: usize) {
    use_value(target);
    let _ = Foo::make();
}
";
        let foo_source = "\
pub struct Foo;
impl Foo {
    pub fn make() -> Self { Foo }
}
";
        let bar_source = "\
pub struct Bar;
impl Bar {
    pub fn make() -> Self { Bar }
}
";
        std::fs::write(src.join("a.rs"), a_source).unwrap();
        std::fs::write(src.join("foo.rs"), foo_source).unwrap();
        std::fs::write(src.join("bar.rs"), bar_source).unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            std::process::Command::new("git")
                .args(["add", "src/a.rs", "src/foo.rs", "src/bar.rs"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );

        let mut app = App::new_test(LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.local_mode = true;
        app.pipeline_context = crate::pipeline::model::PipelineContext::with_source_analyzer(
            Arc::new(rui_tree_sitter::LanguageRegistry::with_builtins()),
        );
        let patch = "\
@@ -1,4 +1,6 @@
 pub fn target() {}
 
 fn caller(target: usize) {
+    use_value(target);
+    let _ = Foo::make();
 }
";
        app.diff_files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];

        // Cursor on `use_value(target);` (line 4): `target` is a local parameter,
        // so `gd` must NOT jump to `pub fn target() {}` on line 1.
        app.diff_cursor = 4;
        app.set_cursor_comment_targets(
            (0..=6)
                .map(|idx| {
                    if idx == 4 {
                        CommentTarget::Line {
                            path: "src/a.rs".to_string(),
                            line: 4,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        }
                    } else {
                        CommentTarget::None
                    }
                })
                .collect(),
        );
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (4, 4)]));
        app.goto_definition_at_cursor();
        assert_eq!(app.diff_cursor, 4);
        assert!(!app.code_nav.definition_selector_open);

        // Cursor on `let _ = Foo::make();` (line 5): workspace lookup should find
        // `Foo` + `Foo::make` in `src/foo.rs`, and must NOT include `Bar::make` from `src/bar.rs`.
        app.diff_cursor = 5;
        app.set_cursor_comment_targets(
            (0..=6)
                .map(|idx| {
                    if idx == 5 {
                        CommentTarget::Line {
                            path: "src/a.rs".to_string(),
                            line: 5,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        }
                    } else {
                        CommentTarget::None
                    }
                })
                .collect(),
        );
        app.set_diff_line_cursor_map(HashMap::from([(5, 5)]));
        app.goto_definition_at_cursor();
        assert!(app.code_nav.definition_selector_open);
        assert!(
            app.code_nav
                .definition_selector_items
                .iter()
                .any(|item| item.path == "src/foo.rs" && item.symbol == "make")
        );
        assert!(
            !app.code_nav
                .definition_selector_items
                .iter()
                .any(|item| item.path == "src/bar.rs"),
            "Bar::make must be filtered out when looking up Foo::make"
        );
    }
}
