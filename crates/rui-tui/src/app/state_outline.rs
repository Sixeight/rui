use super::*;

use crossterm::event::{KeyCode, KeyEvent};

const MAX_SYMBOL_OUTLINE_ITEMS: usize = 400;

impl App {
    /// Open the symbol-level view for the current diff.
    pub(super) fn open_symbol_outline(&mut self) {
        self.code_nav.symbol_outline_search.cancel();
        let mut items =
            crate::definition::build_symbol_outline(self.diff_files(), self.diff_ignore_whitespace);
        let found = items.len();
        if found > MAX_SYMBOL_OUTLINE_ITEMS {
            items.truncate(MAX_SYMBOL_OUTLINE_ITEMS);
            self.set_flash_message(format!(
                "{found} symbols; showing the first {MAX_SYMBOL_OUTLINE_ITEMS}"
            ));
        }

        if items.is_empty() {
            let has_supported_language = self
                .diff_files()
                .iter()
                .any(|file| crate::definition::is_supported_path(&file.path));
            let message = if !self.diff_files().is_empty() && !has_supported_language {
                "Unsupported language: symbol outline supports Rust, Go, TypeScript/JavaScript, Python, Swift, and Kotlin"
            } else {
                "No review-relevant symbols in this diff"
            };
            self.set_flash_message(message.to_string());
            return;
        }

        self.code_nav.symbol_outline_items = items;
        self.code_nav.symbol_outline_index = 0;
        self.code_nav.symbol_outline_open = true;
    }

    pub(crate) fn symbol_outline_matching_indices(&self) -> Vec<usize> {
        let query = self
            .code_nav
            .symbol_outline_search
            .query()
            .trim()
            .to_lowercase();
        self.code_nav
            .symbol_outline_items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                query.is_empty()
                    || [
                        item.name.as_str(),
                        item.signature.as_str(),
                        item.kind,
                        self.diff_files()
                            .get(item.file_index)
                            .map(|file| file.path.as_str())
                            .unwrap_or(""),
                    ]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&query))
            })
            .map(|(index, _)| index)
            .collect()
    }

    pub(super) fn handle_symbol_outline_key(&mut self, key: KeyEvent) -> bool {
        if self.code_nav.symbol_outline_search.editing {
            return self.handle_symbol_outline_search_key(key);
        }

        let matching = self.symbol_outline_matching_indices();
        let len = matching.len();
        if let Some(index) = self.popup_list_target(key, self.code_nav.symbol_outline_index, len) {
            self.code_nav.symbol_outline_index = index;
            return true;
        }
        match key.code {
            KeyCode::Esc => {
                if self.code_nav.symbol_outline_search.query().is_empty() {
                    self.close_symbol_outline();
                } else {
                    self.code_nav.symbol_outline_search.cancel();
                    self.code_nav.symbol_outline_index = 0;
                }
            }
            KeyCode::Char('q') => {
                self.close_symbol_outline();
            }
            KeyCode::Char('/') => {
                self.code_nav.symbol_outline_search.start_editing();
                self.code_nav.symbol_outline_index = 0;
                self.flash_message = None;
            }
            KeyCode::Enter | KeyCode::Char('l') => {
                let Some(&item_index) = matching.get(self.code_nav.symbol_outline_index) else {
                    self.set_flash_message("No matching symbols".to_string());
                    return true;
                };
                let symbol = self
                    .code_nav
                    .symbol_outline_items
                    .get(item_index)
                    .map(|item| {
                        (
                            item.name.clone(),
                            MovedJumpTarget {
                                file_index: item.file_index,
                                diff_idx: item.diff_idx,
                            },
                        )
                    });
                self.close_symbol_outline();
                if let Some((symbol, target)) = symbol {
                    self.diff_focus = DiffFocus::DiffContent;
                    self.jump_to_diff_target(target);
                    self.focus_symbol_in_diff_search(&symbol, target);
                }
            }
            _ => return false,
        }
        true
    }

    /// Keep the existing diff-search highlighting on the symbol that was just
    /// selected, while making `n/N` continue from that definition.
    pub(super) fn focus_symbol_in_diff_search(&mut self, symbol: &str, target: MovedJumpTarget) {
        self.diff_search.cancel();
        textarea_set(&mut self.diff_search.text, symbol);
        self.diff_search.match_idx = self
            .diff_match_lines()
            .iter()
            .position(|&diff_idx| diff_idx == target.diff_idx);
    }

    fn handle_symbol_outline_search_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => {
                self.code_nav.symbol_outline_search.cancel();
                self.code_nav.symbol_outline_index = 0;
            }
            KeyCode::Enter => {
                self.code_nav.symbol_outline_search.stop_editing();
                self.code_nav.symbol_outline_index = 0;
            }
            _ => {
                self.code_nav.symbol_outline_search.text.input(key);
                self.code_nav.symbol_outline_index = 0;
                self.flash_message = None;
            }
        }
        true
    }

    fn close_symbol_outline(&mut self) {
        self.clear_pending_prefix();
        self.code_nav.symbol_outline_open = false;
        self.code_nav.symbol_outline_items.clear();
        self.code_nav.symbol_outline_index = 0;
        self.code_nav.symbol_outline_search.cancel();
    }
}

#[cfg(test)]
impl App {
    /// Lets tests outside the `app` module (e.g. popup rendering tests) set up
    /// symbol-outline state directly, without going through a real diff parse.
    pub(crate) fn set_symbol_outline_for_test(
        &mut self,
        diff_files: Vec<crate::types::DiffFile>,
        items: Vec<crate::definition::SymbolOutline>,
    ) {
        self.diff_files = diff_files;
        self.code_nav.symbol_outline_items = items;
        self.code_nav.symbol_outline_open = true;
        self.code_nav.symbol_outline_index = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::LocalRepo;
    use crate::types::DiffFile;
    use crossterm::event::KeyModifiers;

    fn test_app() -> App {
        App::new_test(LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        })
    }

    #[test]
    fn open_symbol_outline_populates_review_symbols_and_external_fan_in() {
        let mut app = test_app();
        app.diff_files = vec![
            DiffFile::from_patch(
                "src/lib.rs",
                "@@ -1,2 +1,5 @@\n fn helper() {}\n+fn caller() {\n+    helper();\n+}\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/consumer.rs",
                "@@ -1,1 +1,2 @@\n context\n+helper();\n",
                "modified",
            ),
        ];

        app.open_symbol_outline();

        assert!(app.code_nav.symbol_outline_open);
        assert_eq!(app.code_nav.symbol_outline_items.len(), 2);
        assert_eq!(app.code_nav.symbol_outline_items[0].name, "helper");
        assert_eq!(app.code_nav.symbol_outline_items[0].fan_in, 1);
    }

    #[test]
    fn symbol_outline_enter_jumps_to_selected_definition() {
        let mut app = test_app();
        app.diff_focus = DiffFocus::FileList;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,2 @@\n context\n+fn helper() {}\n",
            "modified",
        )];
        app.open_symbol_outline();
        app.set_diff_line_cursor_map(HashMap::from([(2, 2)]));

        assert!(app.handle_symbol_outline_key(KeyEvent::new(
            KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        )));
        assert!(!app.code_nav.symbol_outline_open);
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);
        assert_eq!(app.diff_cursor, 2);
        assert_eq!(app.diff_search.query(), "helper");
        assert_eq!(app.diff_search.match_idx, Some(0));
    }

    #[test]
    fn symbol_outline_uses_standard_list_navigation_keys() {
        let mut app = test_app();
        app.code_nav.symbol_outline_open = true;
        app.code_nav.symbol_outline_items = (0..25)
            .map(|index| crate::definition::SymbolOutline {
                file_index: 0,
                diff_idx: index,
                new_line: index as u64,
                kind: "fn",
                name: format!("symbol_{index}"),
                signature: format!("fn symbol_{index}()"),
                fan_in: 0,
            })
            .collect();
        app.code_nav.symbol_outline_index = 12;

        assert!(
            app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE,))
        );
        assert_eq!(app.pending_prefix, Some(PendingPrefix::Jump));
        assert!(
            app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE,))
        );
        assert_eq!(app.code_nav.symbol_outline_index, 0);
        assert_eq!(app.pending_prefix, None);

        assert!(
            app.handle_symbol_outline_key(
                KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL,)
            )
        );
        assert!(app.code_nav.symbol_outline_index > 0);
        assert!(
            app.handle_symbol_outline_key(
                KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL,)
            )
        );
        assert_eq!(app.code_nav.symbol_outline_index, 0);

        assert!(
            app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE,))
        );
        assert_eq!(app.code_nav.symbol_outline_index, 24);
        assert!(
            app.handle_symbol_outline_key(
                KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL,)
            )
        );
        assert!(app.code_nav.symbol_outline_index < 24);
        assert!(
            app.handle_symbol_outline_key(
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL,)
            )
        );
        assert_eq!(app.code_nav.symbol_outline_index, 24);
    }

    #[test]
    fn symbol_outline_search_filters_results_before_navigation_and_jump() {
        let mut app = test_app();
        app.code_nav.symbol_outline_open = true;
        app.code_nav.symbol_outline_items = vec![
            crate::definition::SymbolOutline {
                file_index: 0,
                diff_idx: 1,
                new_line: 1,
                kind: "fn",
                name: "helper".to_string(),
                signature: "fn helper()".to_string(),
                fan_in: 0,
            },
            crate::definition::SymbolOutline {
                file_index: 0,
                diff_idx: 4,
                new_line: 4,
                kind: "fn",
                name: "caller".to_string(),
                signature: "fn caller()".to_string(),
                fan_in: 0,
            },
            crate::definition::SymbolOutline {
                file_index: 0,
                diff_idx: 7,
                new_line: 7,
                kind: "struct",
                name: "CallConfig".to_string(),
                signature: "struct CallConfig".to_string(),
                fan_in: 0,
            },
        ];

        assert!(
            app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE,))
        );
        for c in "caller".chars() {
            assert!(
                app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE,))
            );
        }

        assert_eq!(app.symbol_outline_matching_indices(), vec![1]);
        assert_eq!(app.code_nav.symbol_outline_index, 0);

        assert!(app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE,)));
        assert!(!app.code_nav.symbol_outline_search.editing);
        assert_eq!(app.code_nav.symbol_outline_search.query(), "caller");
        assert!(app.code_nav.symbol_outline_open);

        app.set_diff_line_cursor_map(HashMap::from([(4, 4)]));
        assert!(app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE,)));
        assert!(!app.code_nav.symbol_outline_open);
        assert_eq!(app.diff_cursor, 4);
    }

    #[test]
    fn symbol_outline_search_escape_clears_query_before_closing() {
        let mut app = test_app();
        app.code_nav.symbol_outline_open = true;
        app.code_nav.symbol_outline_items = vec![crate::definition::SymbolOutline {
            file_index: 0,
            diff_idx: 1,
            new_line: 1,
            kind: "fn",
            name: "helper".to_string(),
            signature: "fn helper()".to_string(),
            fan_in: 0,
        }];

        app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        assert!(app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE,)));
        assert!(app.code_nav.symbol_outline_open);
        assert!(app.code_nav.symbol_outline_search.query().is_empty());

        assert!(app.handle_symbol_outline_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE,)));
        assert!(!app.code_nav.symbol_outline_open);
    }

    #[test]
    fn open_symbol_outline_explains_when_the_language_is_unsupported() {
        let mut app = test_app();
        app.diff_files = vec![DiffFile::from_patch(
            "config.ini",
            "@@ -1,1 +1,2 @@\n context\n+value = true",
            "modified",
        )];

        app.open_symbol_outline();

        assert!(!app.code_nav.symbol_outline_open);
        assert_eq!(
            app.flash_message(),
            Some(
                "Unsupported language: symbol outline supports Rust, Go, TypeScript/JavaScript, Python, Swift, and Kotlin"
            )
        );
    }

    #[test]
    fn open_symbol_outline_explains_when_only_local_bindings_remain() {
        let mut app = test_app();
        app.diff_files = vec![DiffFile::from_patch(
            "src/collector.kt",
            "@@ -1,1 +1,2 @@\n+    val result = collect()\n",
            "modified",
        )];

        app.open_symbol_outline();

        assert!(!app.code_nav.symbol_outline_open);
        assert_eq!(
            app.flash_message(),
            Some("No review-relevant symbols in this diff")
        );
    }
}
