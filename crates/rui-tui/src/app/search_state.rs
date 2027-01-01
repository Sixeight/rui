use ratatui_textarea::TextArea;

#[derive(Debug, Clone)]
pub struct CompletionState {
    pub word_base: String,
    pub word_start: usize,
    pub word_end: usize,
}

#[derive(Debug, Default)]
pub struct SearchState {
    pub text: TextArea<'static>,
    pub editing: bool,
    pub completion_base: Option<String>,
    pub completion: Option<CompletionState>,
    pub match_idx: Option<usize>,
}

impl SearchState {
    pub fn query(&self) -> &str {
        &self.text.lines()[0]
    }

    pub fn cursor_col(&self) -> usize {
        self.text.cursor().1
    }

    pub fn clear_query(&mut self) {
        self.text = TextArea::default();
        self.completion_base = None;
        self.completion = None;
    }

    pub fn start_editing(&mut self) {
        self.clear_query();
        self.editing = true;
    }

    pub fn stop_editing(&mut self) {
        self.completion_base = None;
        self.completion = None;
        self.editing = false;
    }

    pub fn cancel(&mut self) {
        self.clear_query();
        self.completion_base = None;
        self.completion = None;
        self.match_idx = None;
        self.editing = false;
    }

    /// Returns (word, word_start_byte, word_end_byte) for the word at cursor position.
    /// Words are delimited by spaces.
    pub fn word_at_cursor(&self) -> (&str, usize, usize) {
        let text = self.query();
        if text.is_empty() {
            return ("", 0, 0);
        }
        // cursor_col() is character-based; convert to byte offset
        let cursor = text
            .char_indices()
            .nth(self.cursor_col())
            .map(|(i, _)| i)
            .unwrap_or(text.len());

        // Find word start: scan left from cursor (byte-wise, staying on char boundaries)
        let start = text[..cursor].rfind(' ').map(|i| i + 1).unwrap_or(0);

        // Find word end: scan right from cursor
        let end = text[cursor..]
            .find(' ')
            .map(|i| cursor + i)
            .unwrap_or(text.len());

        (&text[start..end], start, end)
    }
}

#[cfg(test)]
mod tests {
    fn make_search(text: &str) -> TextArea<'static> {
        TextArea::new(vec![text.to_string()])
    }

    use super::*;

    #[test]
    fn default_is_empty() {
        let s = SearchState::default();
        assert!(s.query().is_empty());
        assert_eq!(s.cursor_col(), 0);
        assert!(!s.editing);
        assert!(s.completion_base.is_none());
        assert!(s.completion.is_none());
        assert!(s.match_idx.is_none());
    }

    #[test]
    fn start_editing_clears_and_enables() {
        let mut s = SearchState {
            text: make_search("old"),
            ..Default::default()
        };
        s.start_editing();
        assert!(s.query().is_empty());
        assert_eq!(s.cursor_col(), 0);
        assert!(s.editing);
    }

    #[test]
    fn cancel_resets_all() {
        let mut s = SearchState {
            text: make_search("test"),
            editing: true,
            completion_base: Some("te".into()),
            completion: Some(CompletionState {
                word_base: "te".into(),
                word_start: 0,
                word_end: 4,
            }),
            match_idx: Some(2),
        };
        s.cancel();
        assert!(s.query().is_empty());
        assert_eq!(s.cursor_col(), 0);
        assert!(!s.editing);
        assert!(s.completion_base.is_none());
        assert!(s.completion.is_none());
        assert!(s.match_idx.is_none());
    }

    #[test]
    fn stop_editing_preserves_query() {
        let mut s = SearchState {
            text: make_search("test"),
            editing: true,
            completion_base: Some("te".into()),
            ..Default::default()
        };
        s.stop_editing();
        assert_eq!(s.query(), "test");
        assert!(!s.editing);
        assert!(s.completion_base.is_none());
        assert!(s.completion.is_none());
    }

    #[test]
    fn word_at_cursor_empty() {
        let s = SearchState::default();
        assert_eq!(s.word_at_cursor(), ("", 0, 0));
    }

    #[test]
    fn word_at_cursor_single_word() {
        let mut ta = TextArea::new(vec!["hello".to_string()]);
        ta.move_cursor(ratatui_textarea::CursorMove::Jump(0, 3));
        let s = SearchState {
            text: ta,
            ..Default::default()
        };
        assert_eq!(s.word_at_cursor(), ("hello", 0, 5));
    }

    #[test]
    fn word_at_cursor_first_word() {
        let mut ta = TextArea::new(vec!["label:bug fix".to_string()]);
        ta.move_cursor(ratatui_textarea::CursorMove::Jump(0, 5));
        let s = SearchState {
            text: ta,
            ..Default::default()
        };
        assert_eq!(s.word_at_cursor(), ("label:bug", 0, 9));
    }

    #[test]
    fn word_at_cursor_second_word() {
        let mut ta = TextArea::new(vec!["label:bug fix".to_string()]);
        ta.move_cursor(ratatui_textarea::CursorMove::Jump(0, 11));
        let s = SearchState {
            text: ta,
            ..Default::default()
        };
        assert_eq!(s.word_at_cursor(), ("fix", 10, 13));
    }

    #[test]
    fn word_at_cursor_at_boundary() {
        let mut ta = TextArea::new(vec!["a b".to_string()]);
        ta.move_cursor(ratatui_textarea::CursorMove::Jump(0, 2));
        let s = SearchState {
            text: ta,
            ..Default::default()
        };
        assert_eq!(s.word_at_cursor(), ("b", 2, 3));
    }

    #[test]
    fn word_at_cursor_at_end() {
        let mut ta = TextArea::new(vec!["label:bug".to_string()]);
        ta.move_cursor(ratatui_textarea::CursorMove::End);
        let s = SearchState {
            text: ta,
            ..Default::default()
        };
        assert_eq!(s.word_at_cursor(), ("label:bug", 0, 9));
    }

    #[test]
    fn word_at_cursor_cursor_at_space() {
        let mut ta = TextArea::new(vec!["a b".to_string()]);
        ta.move_cursor(ratatui_textarea::CursorMove::Jump(0, 1));
        let s = SearchState {
            text: ta,
            ..Default::default()
        };
        assert_eq!(s.word_at_cursor(), ("a", 0, 1));
    }

    #[test]
    fn clear_query_and_start_editing_reset_completion_state() {
        let mut s = SearchState {
            completion: Some(CompletionState {
                word_base: "au".into(),
                word_start: 0,
                word_end: 2,
            }),
            completion_base: Some("foo".into()),
            ..Default::default()
        };
        s.start_editing();
        assert!(s.completion.is_none());
        assert!(s.completion_base.is_none());
    }
}
