use super::*;
use crossterm::event::{KeyCode, KeyEvent};

impl App {
    pub(super) fn handle_search_editing_key(&mut self, key: KeyEvent) -> bool {
        if !self.search.editing {
            return false;
        }

        match key.code {
            KeyCode::Esc => {
                self.search.cancel();
                self.clamp_selection();
            }
            KeyCode::Enter => {
                self.search.stop_editing();
            }
            KeyCode::Tab | KeyCode::BackTab => {
                use crate::app::search_state::CompletionState;
                let query = self.search.query().to_string();
                let completion_valid = self.search.completion.as_ref().is_some_and(|c| {
                    c.word_start <= c.word_end
                        && c.word_end <= query.len()
                        && query.is_char_boundary(c.word_start)
                        && query.is_char_boundary(c.word_end)
                });
                if !completion_valid {
                    let (word, start, end) = self.search.word_at_cursor();
                    self.search.completion = Some(CompletionState {
                        word_base: word.to_string(),
                        word_start: start,
                        word_end: end,
                    });
                }
                let Some(completion) = self.search.completion.as_ref() else {
                    return true;
                };
                let base = completion.word_base.clone();
                let word_start = completion.word_start;
                let old_end = completion.word_end;
                if !base.is_empty() {
                    let completions = self.search_completions_for_word(&base);
                    if !completions.is_empty() {
                        let current_word = &query[word_start..old_end];
                        let current = completions
                            .iter()
                            .position(|candidate| *candidate == current_word);
                        let next = match key.code {
                            KeyCode::Tab => {
                                current.map(|i| (i + 1) % completions.len()).unwrap_or(0)
                            }
                            _ => current
                                .map(|i| if i == 0 { completions.len() - 1 } else { i - 1 })
                                .unwrap_or(0),
                        };
                        let replacement = &completions[next];
                        let mut new_query = query.clone();
                        new_query.replace_range(word_start..old_end, replacement);
                        let new_end = word_start + replacement.len();
                        textarea_set(&mut self.search.text, &new_query);
                        let cursor_chars = new_query[..new_end].chars().count();
                        self.search
                            .text
                            .move_cursor(ratatui_textarea::CursorMove::Jump(
                                0,
                                cursor_chars as u16,
                            ));
                        if let Some(ref mut completion) = self.search.completion {
                            completion.word_end = new_end;
                        }
                        self.clamp_selection();
                    }
                }
            }
            KeyCode::Up => match self.screen {
                Screen::List => self.move_list_selection_by(-1),
                Screen::Review(_) => {
                    self.file_list_move(-1);
                }
            },
            KeyCode::Down => match self.screen {
                Screen::List => self.move_list_selection_by(1),
                Screen::Review(_) => {
                    self.file_list_move(1);
                }
            },
            _ => {
                self.search.completion = None;
                self.search.text.input(key);
                self.clamp_selection();
            }
        }

        true
    }

    pub(super) fn handle_diff_search_editing_key(&mut self, key: KeyEvent) -> bool {
        if !self.diff_search.editing {
            return false;
        }

        match key.code {
            KeyCode::Esc => {
                self.diff_search.cancel();
            }
            KeyCode::Enter => {
                self.diff_search.stop_editing();
                let query = self.diff_search.query().to_string();
                if let Some(global_query) = query.strip_prefix('*') {
                    textarea_set(&mut self.diff_search.text, global_query);
                    self.perform_global_search();
                } else if !query.is_empty() {
                    self.diff_search.match_idx = None;
                    self.jump_to_diff_match(true);
                }
            }
            KeyCode::Tab | KeyCode::BackTab => {
                if self.diff_search.completion_base.is_none() {
                    self.diff_search.completion_base = Some(self.diff_search.query().to_string());
                }
                let base = self.diff_search.completion_base.clone().unwrap();
                if !base.is_empty() {
                    let completions = self.diff_search_completions(&base);
                    if !completions.is_empty() {
                        let current_query = self.diff_search.query().to_string();
                        let current = completions
                            .iter()
                            .position(|candidate| *candidate == current_query);
                        let next = match key.code {
                            KeyCode::Tab => {
                                current.map(|i| (i + 1) % completions.len()).unwrap_or(0)
                            }
                            _ => current
                                .map(|i| if i == 0 { completions.len() - 1 } else { i - 1 })
                                .unwrap_or(0),
                        };
                        textarea_set(&mut self.diff_search.text, &completions[next]);
                    }
                }
            }
            _ => {
                self.diff_search.completion_base = None;
                self.diff_search.text.input(key);
            }
        }

        true
    }

    pub(super) fn handle_pending_global_y_key(&mut self, key: KeyEvent) -> bool {
        if self.pending_prefix != Some(PendingPrefix::Yank) {
            return false;
        }

        match key.code {
            KeyCode::Char('n') => {
                self.clear_pending_prefix();
                self.flash_message = None;
                if matches!(self.screen, Screen::List) && !self.marked_prs.is_empty() {
                    let numbers: Vec<String> = self
                        .marked_prs
                        .iter()
                        .copied()
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .filter_map(|i| self.pull_requests.get(i))
                        .map(|pr| pr.number.to_string())
                        .collect();
                    let text = numbers.join("\n");
                    let count = numbers.len();
                    copy_to_clipboard(&text);
                    self.marked_prs.clear();
                    self.flash_message =
                        Some((format!("Copied {count} PR numbers"), self.tick_count + 25));
                } else {
                    let pr_idx = match self.screen {
                        Screen::List => Some(self.selected_index),
                        Screen::Review(idx) => Some(idx),
                    };
                    if let Some(pr) = pr_idx.and_then(|i| self.pull_requests.get(i)) {
                        let number = pr.number.to_string();
                        copy_to_clipboard(&number);
                        self.flash_message =
                            Some((format!("Copied PR number: {number}"), self.tick_count + 25));
                    }
                }
                true
            }
            KeyCode::Char('b') => {
                self.clear_pending_prefix();
                self.flash_message = None;
                let pr_idx = match self.screen {
                    Screen::List => Some(self.selected_index),
                    Screen::Review(idx) => Some(idx),
                };
                if let Some(pr) = pr_idx.and_then(|i| self.pull_requests.get(i))
                    && !pr.head_ref_name.is_empty()
                {
                    copy_to_clipboard(&pr.head_ref_name);
                    self.flash_message = Some((
                        format!("Copied: {}", pr.head_ref_name),
                        self.tick_count + 25,
                    ));
                }
                true
            }
            KeyCode::Char('u') => {
                self.clear_pending_prefix();
                self.flash_message = None;
                self.copy_pr_url();
                true
            }
            _ => false,
        }
    }
}
