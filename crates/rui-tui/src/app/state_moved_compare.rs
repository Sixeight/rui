use super::*;

#[derive(Debug)]
pub(crate) struct MovedComparison {
    pub before_path: String,
    pub after_path: String,
    pub before: Vec<(u64, String)>,
    pub after: Vec<(u64, String)>,
    pub rows: Vec<(Option<usize>, Option<usize>)>,
    pub scroll: usize,
    pub horizontal_scroll: usize,
    pub viewport_height: Cell<usize>,
}

impl App {
    pub(crate) fn moved_comparison(&self) -> Option<&MovedComparison> {
        self.moved_comparison.as_ref()
    }

    pub(super) fn open_moved_comparison(&mut self) {
        let current =
            self.cursor_maps
                .borrow()
                .diff_lines
                .iter()
                .find_map(|(&diff_idx, &cursor)| {
                    (cursor == self.diff_cursor).then_some(MovedJumpTarget {
                        file_index: self.diff_file_index,
                        diff_idx,
                    })
                });
        let fallback = self.moved_target_at_cursor(self.diff_cursor);
        self.moved_comparison = current
            .and_then(|target| {
                comparison_for_target(
                    self.diff_files(),
                    self.moved_code(),
                    target,
                    self.diff_ignore_whitespace,
                )
            })
            .or_else(|| {
                fallback.and_then(|target| {
                    comparison_for_target(
                        self.diff_files(),
                        self.moved_code(),
                        target,
                        self.diff_ignore_whitespace,
                    )
                })
            });
        if self.moved_comparison.is_none() {
            self.set_flash_message("No detected moved block at cursor".into());
        }
    }

    pub(super) fn scroll_moved_comparison(&mut self, delta: isize) {
        if let Some(comparison) = &mut self.moved_comparison {
            let last = comparison
                .rows
                .len()
                .saturating_sub(comparison.viewport_height.get().max(1));
            comparison.scroll = comparison
                .scroll
                .min(last)
                .saturating_add_signed(delta)
                .min(last);
        }
    }

    pub(super) fn handle_moved_comparison_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        use crossterm::event::KeyCode;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.moved_comparison = None,
            KeyCode::Char('j') | KeyCode::Down => self.scroll_moved_comparison(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll_moved_comparison(-1),
            KeyCode::PageDown | KeyCode::PageUp => {
                let page =
                    self.moved_comparison
                        .as_ref()
                        .map_or(1, |c| c.viewport_height.get().max(1)) as isize;
                self.scroll_moved_comparison(if key.code == KeyCode::PageDown {
                    page
                } else {
                    -page
                });
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if let Some(c) = &mut self.moved_comparison {
                    c.horizontal_scroll = c.horizontal_scroll.saturating_sub(4);
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if let Some(c) = &mut self.moved_comparison {
                    use unicode_width::UnicodeWidthStr;
                    let max = c
                        .before
                        .iter()
                        .chain(&c.after)
                        .map(|(_, s)| s.width())
                        .max()
                        .unwrap_or(0)
                        .saturating_sub(1);
                    c.horizontal_scroll = c.horizontal_scroll.saturating_add(4).min(max);
                }
            }
            _ => {}
        }
        true
    }
}

fn comparison_for_target(
    files: &[DiffFile],
    moved: &MovedCodeMap,
    target: MovedJumpTarget,
    ignore_whitespace: bool,
) -> Option<MovedComparison> {
    let moved = moved.for_whitespace_mode(ignore_whitespace);
    let hunks = crate::pipeline::preprocess::preprocess_hunks(
        &files.get(target.file_index)?.hunks,
        ignore_whitespace,
    );
    let target_line = walk_diff(&hunks).find(|line| line.diff_idx == target.diff_idx)?;
    let removed = matches!(target_line.kind, DiffWalkKind::Line(DiffLine::Removed(_)));
    if !removed && !matches!(target_line.kind, DiffWalkKind::Line(DiffLine::Added(_))) {
        return None;
    }
    let number = if removed {
        target_line.old_line
    } else {
        target_line.new_line
    };
    for start in walk_diff(&hunks) {
        let Some(block) = moved.block(target.file_index, start.diff_idx) else {
            continue;
        };
        if matches!(start.kind, DiffWalkKind::Line(DiffLine::Removed(_))) != removed {
            continue;
        }
        let Some(pair) = moved.partner(target.file_index, start.diff_idx) else {
            continue;
        };
        let Some(reverse) = moved.block(pair.partner_file_index, pair.partner_diff_idx) else {
            continue;
        };
        if reverse.partner_file_index != target.file_index
            || !(reverse.partner_start_line..=reverse.partner_end_line).contains(&number)
        {
            continue;
        }
        let partner_file = files.get(block.partner_file_index)?;
        let partner_hunks =
            crate::pipeline::preprocess::preprocess_hunks(&partner_file.hunks, ignore_whitespace);
        let own = comparison_lines(
            &hunks,
            removed,
            reverse.partner_start_line,
            reverse.partner_end_line,
        )?;
        let partner = comparison_lines(
            &partner_hunks,
            !removed,
            block.partner_start_line,
            block.partner_end_line,
        )?;
        let own_path = if removed {
            files[target.file_index]
                .previous_path
                .as_ref()
                .unwrap_or(&files[target.file_index].path)
        } else {
            &files[target.file_index].path
        };
        let partner_path = if removed {
            &partner_file.path
        } else {
            partner_file
                .previous_path
                .as_ref()
                .unwrap_or(&partner_file.path)
        };
        let (before_path, after_path, before, after) = if removed {
            (own_path.clone(), partner_path.clone(), own, partner)
        } else {
            (partner_path.clone(), own_path.clone(), partner, own)
        };
        let before_text: Vec<_> = before.iter().map(|(_, s)| s.as_str()).collect();
        let after_text: Vec<_> = after.iter().map(|(_, s)| s.as_str()).collect();
        let diff = similar::TextDiffConfig::default()
            .algorithm(similar::Algorithm::Patience)
            .diff_slices(&before_text, &after_text);
        let rows = diff
            .ops()
            .iter()
            .flat_map(|op| {
                let old = op.old_range();
                let new = op.new_range();
                (0..old.len().max(new.len())).map(move |i| {
                    (
                        (i < old.len()).then_some(old.start + i),
                        (i < new.len()).then_some(new.start + i),
                    )
                })
            })
            .collect();
        return Some(MovedComparison {
            before_path,
            after_path,
            before,
            after,
            rows,
            scroll: 0,
            horizontal_scroll: 0,
            viewport_height: Cell::new(1),
        });
    }
    None
}

fn comparison_lines(
    hunks: &[DiffHunk],
    removed: bool,
    start: u64,
    end: u64,
) -> Option<Vec<(u64, String)>> {
    let lines: Vec<_> = walk_diff(hunks)
        .filter_map(|line| {
            let (number, content) = match line.kind {
                DiffWalkKind::Line(DiffLine::Removed(content)) if removed => {
                    (line.old_line, content)
                }
                DiffWalkKind::Line(DiffLine::Added(content)) if !removed => {
                    (line.new_line, content)
                }
                _ => return None,
            };
            (start..=end)
                .contains(&number)
                .then(|| (number, content.clone()))
        })
        .collect();
    (end >= start && lines.len() as u64 == end - start + 1).then_some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved_files() -> Vec<DiffFile> {
        vec![
            DiffFile::from_patch(
                "before.rs",
                "@@ -10,4 +10,0 @@\n-fn check(x: i32) {\n-    validate(x);\n-    record(x);\n-}\n",
                "modified",
            ),
            DiffFile::from_patch(
                "after.rs",
                "@@ -30,0 +30,4 @@\n+fn check(x: i32) {\n+    validate(x);\n+    record(x);\n+}\n",
                "modified",
            ),
        ]
    }

    #[test]
    fn moved_comparison_from_either_side_includes_whole_block_in_before_after_order() {
        let files = moved_files();
        let moved = detect_moved_code(&files, 3);
        for file_index in 0..2 {
            let comparison = comparison_for_target(
                &files,
                &moved,
                MovedJumpTarget {
                    file_index,
                    diff_idx: 2,
                },
                false,
            )
            .expect("detected move should be comparable");
            assert_eq!(comparison.before_path, "before.rs");
            assert_eq!(comparison.after_path, "after.rs");
            assert_eq!(comparison.before.len(), 3);
            assert_eq!(comparison.before[0], (10, "fn check(x: i32) {".to_string()));
            assert_eq!(comparison.after[2], (32, "    record(x);".to_string()));
        }
    }

    #[test]
    fn moved_comparison_overlay_keeps_navigation_and_comments_unchanged() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
        let mut app = App::new_test(crate::local::LocalRepo {
            root: PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = moved_files();
        let mut patch = String::from(
            "@@ -10,64 +10,60 @@\n-fn check(x: i32) {\n-    validate(x);\n-    record(x);\n-}\n",
        );
        for i in 0..60 {
            patch.push_str(&format!(" context {i}\n"));
        }
        app.diff_files[0] = DiffFile::from_patch("before.rs", &patch, "modified");
        app.moved_code = detect_moved_code(&app.diff_files, 3);
        app.diff_cursor = 2;
        app.diff_scroll = 1;
        app.diff_h_scroll = 4;
        app.set_cursor_moved_targets(vec![
            None,
            None,
            Some(MovedJumpTarget {
                file_index: 1,
                diff_idx: 2,
            }),
        ]);
        let original = (
            app.diff_file_index,
            app.diff_cursor,
            app.diff_scroll,
            app.diff_h_scroll,
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('M'), KeyModifiers::NONE));
        assert_eq!(app.active_overlay(), Some(OverlayState::MovedComparison));
        for code in [
            KeyCode::Char('j'),
            KeyCode::Char('l'),
            KeyCode::Char('c'),
            KeyCode::Char('C'),
        ] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            (
                app.diff_file_index,
                app.diff_cursor,
                app.diff_scroll,
                app.diff_h_scroll
            ),
            original
        );
        assert!(app.review.pending_comments.is_empty());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.moved_comparison.is_none());
        assert_eq!(
            (
                app.diff_file_index,
                app.diff_cursor,
                app.diff_scroll,
                app.diff_h_scroll
            ),
            original
        );
        assert!(app.jump_list.is_empty());
    }

    #[test]
    fn moved_comparison_opens_from_destination_without_a_direct_jump_target() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = moved_files();
        app.moved_code = detect_moved_code(&app.diff_files, 3);
        app.diff_file_index = 1;
        app.diff_cursor = 4;
        app.set_diff_line_cursor_map(HashMap::from([(2, 4)]));
        app.set_cursor_moved_targets(vec![None; 5]);

        app.open_moved_comparison();

        let comparison = app
            .moved_comparison()
            .expect("destination line should open its moved comparison");
        assert_eq!(comparison.before_path, "before.rs");
        assert_eq!(comparison.after_path, "after.rs");
    }

    #[test]
    fn moved_comparison_falls_back_when_the_cursor_row_maps_to_an_unmoved_line() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_focus = DiffFocus::DiffContent;
        app.diff_files = moved_files();
        app.moved_code = detect_moved_code(&app.diff_files, 3);
        app.diff_cursor = 4;
        app.set_diff_line_cursor_map(HashMap::from([(0, 4)]));
        app.set_cursor_moved_targets(vec![
            None,
            None,
            None,
            None,
            Some(MovedJumpTarget {
                file_index: 1,
                diff_idx: 2,
            }),
        ]);

        app.open_moved_comparison();

        assert!(app.moved_comparison().is_some());
    }

    #[test]
    fn moved_comparison_keeps_edits_between_detected_lines_and_uses_selected_whitespace_mode() {
        let files = vec![
            DiffFile::from_patch(
                "before.rs",
                "@@ -1,6 +1,2 @@\n-let same = 1;\n+let same  = 1;\n unchanged\n-fn compute() {\n-    let value =\n-        1;\n-    consume(value);\n",
                "modified",
            ),
            DiffFile::from_patch(
                "after.rs",
                "@@ -20,0 +20,4 @@\n+fn compute() {\n+    let value =\n+        2;\n+    consume(value);\n",
                "modified",
            ),
        ];
        let moved = detect_moved_code(&files, 3);
        for ignore_whitespace in [false, true] {
            let hunks =
                crate::pipeline::preprocess::preprocess_hunks(&files[0].hunks, ignore_whitespace);
            let start = walk_diff(&hunks).find(|line| matches!(line.kind, DiffWalkKind::Line(DiffLine::Removed(text)) if text == "fn compute() {")).unwrap().diff_idx;
            let c = comparison_for_target(
                &files,
                &moved,
                MovedJumpTarget {
                    file_index: 0,
                    diff_idx: start,
                },
                ignore_whitespace,
            )
            .unwrap();
            assert_eq!(c.before[2].1, "        1;");
            assert_eq!(c.after[2].1, "        2;");
            assert_eq!(
                c.rows,
                vec![
                    (Some(0), Some(0)),
                    (Some(1), Some(1)),
                    (Some(2), Some(2)),
                    (Some(3), Some(3))
                ]
            );
        }
    }

    #[test]
    fn moved_comparison_supports_same_file_moves_and_renamed_sources() {
        let files = vec![DiffFile::from_patch(
            "lib.rs",
            "@@ -1,6 +1,6 @@\n-fn check() {\n-    validate();\n-    record();\n context one\n context two\n+fn check() {\n+    validate();\n+    record();\n",
            "modified",
        )];
        let moved = detect_moved_code(&files, 3);
        let c = comparison_for_target(
            &files,
            &moved,
            MovedJumpTarget {
                file_index: 0,
                diff_idx: 1,
            },
            false,
        )
        .unwrap();
        assert_eq!(c.before_path, c.after_path);
        assert_ne!(c.before[0].0, c.after[0].0);
        let mut files = moved_files();
        files[0].previous_path = Some("original.rs".into());
        let moved = detect_moved_code(&files, 3);
        let c = comparison_for_target(
            &files,
            &moved,
            MovedJumpTarget {
                file_index: 1,
                diff_idx: 2,
            },
            false,
        )
        .unwrap();
        assert_eq!(c.before_path, "original.rs");
    }

    #[test]
    fn moved_comparison_does_not_guess_for_unmapped_lines() {
        let files = moved_files();
        assert!(
            comparison_for_target(
                &files,
                &MovedCodeMap::empty(),
                MovedJumpTarget {
                    file_index: 0,
                    diff_idx: 2
                },
                false
            )
            .is_none()
        );
    }
}
