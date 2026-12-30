use super::*;

use crossterm::event::{KeyCode, KeyEvent};

/// How many rows the `gr` candidate popup will show before truncating.
const MAX_REFERENCE_CANDIDATES: usize = 20;

/// How many sites a single symbol may contribute before the rest are dropped.
///
/// Without this, one symbol on a multi-symbol usage line could crowd out
/// every other symbol's references once the popup is truncated to
/// `MAX_REFERENCE_CANDIDATES`.
const MAX_SITES_PER_SYMBOL: usize = 20;

impl App {
    /// `gR` — inspect reference candidates without leaving the current diff row.
    pub(super) fn peek_references_at_cursor(&mut self) {
        let mut candidates = self.reference_candidates_at_cursor();
        let found = candidates.len();
        if found > MAX_REFERENCE_CANDIDATES {
            candidates.truncate(MAX_REFERENCE_CANDIDATES);
            self.set_flash_message(format!(
                "{found} references; showing the first {MAX_REFERENCE_CANDIDATES}"
            ));
        }
        if candidates.is_empty() {
            self.set_flash_message("No reference in this diff".to_string());
            return;
        }
        self.code_nav.reference_selector_items = candidates;
        self.code_nav.reference_selector_index = 0;
        self.code_nav.reference_selector_open = true;
    }

    /// `gr` — jump to a reference of the symbol on the cursor line.
    ///
    /// Only references that appear in the diff are reachable, same as `gd`.
    pub(super) fn goto_references_at_cursor(&mut self) {
        let mut candidates = self.reference_candidates_at_cursor();
        let found = candidates.len();
        if found > MAX_REFERENCE_CANDIDATES {
            candidates.truncate(MAX_REFERENCE_CANDIDATES);
            self.set_flash_message(format!(
                "{found} references; showing the first {MAX_REFERENCE_CANDIDATES}"
            ));
        }

        match candidates.len() {
            0 => self.set_flash_message("No reference in this diff".to_string()),
            1 => self.jump_to_diff_target(candidates[0].target),
            _ => {
                self.code_nav.reference_selector_items = candidates;
                self.code_nav.reference_selector_index = 0;
                self.code_nav.reference_selector_open = true;
            }
        }
    }

    /// References for the symbol at the cursor.
    ///
    /// The cursor line decides which symbols are searched:
    ///
    /// - A declaration line (`definition_in_line` matches) searches exactly
    ///   the declared symbol. This is the primary use case: a signature
    ///   changed, who calls it? There is never any ambiguity to resolve.
    /// - Any other line searches every identifier on it that `definition_index`
    ///   already knows about (i.e. every symbol the diff actually defines
    ///   somewhere). Filtering through the definition index recreates the
    ///   sparseness that makes `gd`'s own "every identifier is a candidate"
    ///   heuristic safe — without it, common words with no fixed meaning
    ///   (`name`, `value`, ...) would flood the popup.
    fn reference_candidates_at_cursor(&self) -> Vec<ReferenceCandidate> {
        let Some((path, content, cursor_diff_idx)) = self.cursor_source_line() else {
            return Vec::new();
        };
        let cursor_new_line = match self.resolve_comment_target() {
            Some(CommentTarget::Line { line, side, .. }) if side == "RIGHT" => Some(line),
            _ => None,
        };

        let files = self.diff_files();
        let current_file = self.diff_file_index;
        let Some(diff_file) = files.get(current_file) else {
            return Vec::new();
        };
        let ignore_whitespace = self.diff_ignore_whitespace;
        let source_root = self.related_source_root();
        let analyzer = self.pipeline_context.source_analyzer();

        let targets: Vec<(String, Vec<(String, rui_core::source::SourceSymbolDef)>)> =
            if let Some(def) = crate::definition::cursor_line_definition(
                diff_file,
                ignore_whitespace,
                cursor_diff_idx,
                cursor_new_line,
                &content,
                source_root.as_deref(),
                analyzer,
            ) {
                let name = def.name.clone();
                vec![(name, vec![(path.clone(), def)])]
            } else {
                let index = self.definition_index();
                let usages = crate::definition::cursor_line_usages(
                    diff_file,
                    ignore_whitespace,
                    cursor_diff_idx,
                    cursor_new_line,
                    &content,
                    source_root.as_deref(),
                    analyzer,
                );
                let mut grouped: Vec<(String, Vec<(String, rui_core::source::SourceSymbolDef)>)> =
                    Vec::new();
                for usage in &usages {
                    let Some(sites) = index.get(&usage.name) else {
                        continue;
                    };
                    let compatible_defs: Vec<(String, rui_core::source::SourceSymbolDef)> = sites
                        .iter()
                        .filter_map(|site| {
                            let target_file = files.get(site.file_index)?;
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
                            .then(|| (target_file.path.clone(), def))
                        })
                        .collect();
                    if compatible_defs.is_empty() {
                        continue;
                    }
                    if let Some((_, existing)) =
                        grouped.iter_mut().find(|(sym, _)| sym == &usage.name)
                    {
                        for pair in compatible_defs {
                            if !existing.contains(&pair) {
                                existing.push(pair);
                            }
                        }
                    } else {
                        grouped.push((usage.name.clone(), compatible_defs));
                    }
                }
                grouped
            };

        if targets.is_empty() {
            return Vec::new();
        }

        let mut out: Vec<ReferenceCandidate> = Vec::new();

        for (name, defs) in targets {
            let mut sites: Vec<crate::definition::ReferenceSite> = Vec::new();
            for (def_path, def) in &defs {
                for site in crate::definition::find_compatible_references(
                    files,
                    ignore_whitespace,
                    def_path,
                    def,
                    source_root.as_deref(),
                    analyzer,
                ) {
                    if site.file_index == current_file && site.diff_idx == cursor_diff_idx {
                        continue;
                    }
                    if !sites
                        .iter()
                        .any(|s| s.file_index == site.file_index && s.diff_idx == site.diff_idx)
                    {
                        sites.push(site);
                    }
                }
            }
            sites.sort_by_key(|site| {
                (
                    site.file_index != current_file,
                    site.file_index,
                    site.diff_idx,
                )
            });

            let mut added_for_symbol = 0;
            for site in sites {
                if added_for_symbol >= MAX_SITES_PER_SYMBOL {
                    break;
                }
                if out.iter().any(|existing| {
                    existing.target.file_index == site.file_index
                        && existing.target.diff_idx == site.diff_idx
                }) {
                    continue;
                }
                let Some(file) = files.get(site.file_index) else {
                    continue;
                };
                out.push(ReferenceCandidate {
                    symbol: name.clone(),
                    path: file.path.clone(),
                    new_line: site.new_line,
                    target: MovedJumpTarget {
                        file_index: site.file_index,
                        diff_idx: site.diff_idx,
                    },
                });
                added_for_symbol += 1;
            }
        }

        out
    }

    pub(super) fn handle_reference_selector_key(&mut self, key: KeyEvent) -> bool {
        let len = self.code_nav.reference_selector_items.len();
        if let Some(index) =
            self.popup_list_target(key, self.code_nav.reference_selector_index, len)
        {
            self.code_nav.reference_selector_index = index;
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.close_reference_selector();
            }
            KeyCode::Enter | KeyCode::Char('l') => {
                let target = self
                    .code_nav
                    .reference_selector_items
                    .get(self.code_nav.reference_selector_index)
                    .map(|item| item.target);
                self.close_reference_selector();
                if let Some(target) = target {
                    self.jump_to_diff_target(target);
                }
            }
            _ => return false,
        }
        true
    }

    fn close_reference_selector(&mut self) {
        self.code_nav.reference_selector_open = false;
        self.code_nav.reference_selector_items.clear();
        self.code_nav.reference_selector_index = 0;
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

    fn app_with_cursor_on_declaration() -> App {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch("src/a.rs", PATCH, "modified")];
        app.diff_cursor = 1;
        app.set_cursor_comment_targets(
            (0..5)
                .map(|idx| {
                    if idx == 1 {
                        CommentTarget::Line {
                            path: "src/a.rs".to_string(),
                            line: 1,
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
    fn jumps_to_the_call_site_from_the_declaration_line() {
        let mut app = app_with_cursor_on_declaration();
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (4, 4)]));

        app.goto_references_at_cursor();

        assert_eq!(app.diff_cursor, 4);
        assert!(!app.code_nav.reference_selector_open);
        assert_eq!(app.jump_list.last(), Some(&(0, 1)));
    }

    #[test]
    fn jumps_to_the_declaration_from_a_usage_line() {
        let mut app = app_with_cursor_on_call_site();
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (4, 4)]));

        app.goto_references_at_cursor();

        assert_eq!(app.diff_cursor, 1);
        assert!(!app.code_nav.reference_selector_open);
    }

    /// The usage line `let x = self.config.get(name, value);` mentions several
    /// identifiers, but only ones the diff actually defines somewhere should
    /// ever become candidates — otherwise a single common word could crowd out
    /// the real answer once results are capped.
    #[test]
    fn usage_line_candidates_are_filtered_through_the_definition_index() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch =
            "@@ -1,3 +1,4 @@\n fn helper() {}\n fn name() {}\n+    let value = helper(name);\n";
        app.diff_files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];
        app.diff_cursor = 3;
        app.set_cursor_comment_targets(vec![
            CommentTarget::None,
            CommentTarget::None,
            CommentTarget::None,
            CommentTarget::Line {
                path: "src/a.rs".to_string(),
                line: 3,
                side: "RIGHT".to_string(),
                start_line: None,
                start_side: None,
            },
        ]);
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (2, 2), (3, 3)]));

        app.goto_references_at_cursor();

        assert!(
            app.code_nav.reference_selector_open,
            "helper and name are both defined in this diff"
        );
        let symbols: Vec<_> = app
            .code_nav
            .reference_selector_items
            .iter()
            .map(|item| item.symbol.as_str())
            .collect();
        assert!(symbols.contains(&"helper"));
        assert!(symbols.contains(&"name"));
        assert!(
            !symbols.contains(&"value"),
            "`value` is never defined in this diff"
        );
    }

    #[test]
    fn falls_back_to_the_nearest_visible_line_when_the_reference_is_folded() {
        let mut app = app_with_cursor_on_call_site();
        app.set_diff_line_cursor_map(HashMap::from([(2, 2)]));

        app.goto_references_at_cursor();

        assert_eq!(app.diff_cursor, 2);
        assert!(app.flash_message.is_some());
    }

    #[test]
    fn opens_the_picker_when_several_sites_reference_the_symbol() {
        let mut app = app_with_cursor_on_declaration();
        app.diff_files.push(DiffFile::from_patch(
            "src/b.rs",
            "@@ -1,1 +1,2 @@\n context\n+    target();\n",
            "modified",
        ));
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (4, 4)]));

        app.goto_references_at_cursor();

        assert!(app.code_nav.reference_selector_open);
        assert_eq!(app.code_nav.reference_selector_items.len(), 2);
        assert_eq!(
            app.code_nav.reference_selector_items[0].target.file_index, 0,
            "the same-file call site sorts before the cross-file one"
        );
    }

    #[test]
    fn peek_opens_the_picker_for_a_single_reference_without_jumping() {
        let mut app = app_with_cursor_on_declaration();
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (4, 4)]));

        app.peek_references_at_cursor();

        assert!(app.code_nav.reference_selector_open);
        assert_eq!(app.code_nav.reference_selector_items.len(), 1);
        assert_eq!(app.diff_cursor, 1);
        assert!(app.jump_list.is_empty());
    }

    #[test]
    fn reports_when_nothing_in_the_diff_references_the_symbol() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "src/a.rs",
            "@@ -1,1 +1,1 @@\n fn lonely() {}\n",
            "modified",
        )];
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

        app.goto_references_at_cursor();

        assert_eq!(app.diff_cursor, 1);
        assert!(!app.code_nav.reference_selector_open);
        assert!(app.flash_message.is_some());
    }

    #[test]
    fn cross_file_jump_resolves_through_the_shared_diff_target_resolver() {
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
    fn gr_from_free_fn_excludes_comments_strings_field_access_and_method_calls() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch = "\
@@ -1,2 +1,9 @@
 fn target() {}
+    // target in comment
+    let s = \"target\";
+    let a = item.target;
+    let b = item.target();
+    let target = 1;
+    Foo { target: 2 };
+    target();
";
        let ts_patch = "@@ -0,0 +1,2 @@\n+target();\n";
        app.diff_files = vec![
            DiffFile::from_patch("src/a.rs", patch, "modified"),
            DiffFile::from_patch("web/a.ts", ts_patch, "added"),
        ];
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
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (8, 8)]));

        app.peek_references_at_cursor();

        assert!(app.code_nav.reference_selector_open);
        assert_eq!(
            app.code_nav.reference_selector_items.len(),
            1,
            "only the real call `target();` should remain, got: {:?}",
            app.code_nav
                .reference_selector_items
                .iter()
                .map(|i| (&i.path, i.new_line))
                .collect::<Vec<_>>()
        );
        assert_eq!(app.code_nav.reference_selector_items[0].path, "src/a.rs");
        assert_eq!(app.code_nav.reference_selector_items[0].new_line, 8);
    }

    #[test]
    fn gr_from_associated_fn_excludes_other_type_qualifiers_and_definitions() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch = "\
@@ -0,0 +1,11 @@
+impl Foo {
+    pub fn build() -> Self { Foo }
+}
+impl Bar {
+    pub fn build() -> Self { Bar }
+}
+fn caller() {
+    let _ = Vec::build();
+    let _ = Bar::build();
+    let _ = Foo::build();
+}
";
        app.diff_files = vec![DiffFile::from_patch("src/a.rs", patch, "added")];
        app.diff_cursor = 2;
        app.set_cursor_comment_targets(
            (0..=11)
                .map(|idx| {
                    if idx == 2 {
                        CommentTarget::Line {
                            path: "src/a.rs".to_string(),
                            line: 2,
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
        app.set_diff_line_cursor_map(HashMap::from([(2, 2), (10, 10)]));

        app.peek_references_at_cursor();

        assert!(app.code_nav.reference_selector_open);
        assert_eq!(app.code_nav.reference_selector_items.len(), 1);
        assert_eq!(app.code_nav.reference_selector_items[0].new_line, 10);
    }

    #[test]
    fn gr_from_method_excludes_bare_calls_field_access_and_other_impl_self_calls() {
        let mut app = App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch = "\
@@ -0,0 +1,15 @@
+impl Foo {
+    pub fn render(&self) {}
+    pub fn draw(&self) {
+        self.render();
+    }
+}
+impl Bar {
+    pub fn render(&self) {}
+    pub fn draw(&self) {
+        self.render();
+    }
+}
+fn other(x: &Foo) {
+    render();
+    let _ = x.render;
+    x.render();
+}
";
        app.diff_files = vec![DiffFile::from_patch("src/a.rs", patch, "added")];
        app.diff_cursor = 2;
        app.set_cursor_comment_targets(
            (0..=16)
                .map(|idx| {
                    if idx == 2 {
                        CommentTarget::Line {
                            path: "src/a.rs".to_string(),
                            line: 2,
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
        app.set_diff_line_cursor_map(HashMap::from([(2, 2), (4, 4), (16, 16)]));

        app.peek_references_at_cursor();

        assert!(app.code_nav.reference_selector_open);
        let lines: Vec<u64> = app
            .code_nav
            .reference_selector_items
            .iter()
            .map(|i| i.new_line)
            .collect();
        assert_eq!(
            lines,
            vec![4, 16],
            "only Foo's self.render() and x.render() should match"
        );
    }

    #[test]
    fn gr_with_tree_sitter_excludes_shadowed_local_parameter_usage() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let a_source = "\
pub fn target() {}

fn caller(target: usize) {
    use_value(target);
}

fn real_caller() {
    target();
}
";
        std::fs::write(src.join("a.rs"), a_source).unwrap();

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
@@ -1,6 +1,9 @@
 pub fn target() {}
 
 fn caller(target: usize) {
+    use_value(target);
 }
 
 fn real_caller() {
+    target();
 }
";
        app.diff_files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];
        app.diff_cursor = 1;
        app.set_cursor_comment_targets(
            (0..=9)
                .map(|idx| {
                    if idx == 1 {
                        CommentTarget::Line {
                            path: "src/a.rs".to_string(),
                            line: 1,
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
        app.set_diff_line_cursor_map(HashMap::from([(1, 1), (8, 8)]));

        app.peek_references_at_cursor();

        assert!(app.code_nav.reference_selector_open);
        assert_eq!(app.code_nav.reference_selector_items.len(), 1);
        assert_eq!(
            app.code_nav.reference_selector_items[0].new_line, 8,
            "shadowed parameter `target` on line 4 must not be reported as a reference to fn target"
        );
    }
}
