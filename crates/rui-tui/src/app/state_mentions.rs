use super::*;

impl App {
    /// Returns the comment text and the cursor's byte offset.
    fn comment_text_and_byte_pos(&self) -> (String, usize) {
        let full = textarea_text(&self.comment);
        let ratatui_textarea::DataCursor(row, col) = self.comment.cursor();
        let row_byte_start: usize = full.split('\n').take(row).map(|l| l.len() + 1).sum();
        let current_line = full.split('\n').nth(row).unwrap_or("");
        let col_bytes = current_line
            .char_indices()
            .nth(col)
            .map(|(i, _)| i)
            .unwrap_or(current_line.len());
        let byte_pos = (row_byte_start + col_bytes).min(full.len());
        (full, byte_pos)
    }

    pub(super) fn mention_partial(&self) -> Option<String> {
        let (full, byte_pos) = self.comment_text_and_byte_pos();
        let before = &full[..byte_pos];
        let token = before
            .rsplit(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("");
        token.strip_prefix('@').map(|s| s.to_string())
    }

    pub(super) fn collect_mention_candidates(&self, partial: &str) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut candidates = Vec::new();
        let partial_lower = partial.to_lowercase();

        if let Screen::Review(idx) = self.screen
            && let Some(pr) = self.pull_requests.get(idx)
        {
            if seen.insert(pr.author.clone()) {
                candidates.push(pr.author.clone());
            }
            for reviewer in &pr.reviewers {
                if seen.insert(reviewer.login.clone()) {
                    candidates.push(reviewer.login.clone());
                }
            }
        }

        for threads in self.diff_comments.values() {
            for thread in threads {
                for comment in &thread.comments {
                    if seen.insert(comment.author.clone()) {
                        candidates.push(comment.author.clone());
                    }
                }
            }
        }

        for comment in self.pr_comments.iter() {
            if seen.insert(comment.author.clone()) {
                candidates.push(comment.author.clone());
            }
        }

        candidates.retain(|user| user.to_lowercase().starts_with(&partial_lower));
        candidates.sort_by_cached_key(|user| user.to_lowercase());
        candidates
    }

    pub(super) fn complete_mention(&mut self) {
        let selected = match self.mention_candidates.get(self.mention_index).cloned() {
            Some(candidate) => candidate,
            None => {
                self.mention_active = false;
                return;
            }
        };

        let (full, byte_pos) = self.comment_text_and_byte_pos();
        let before = &full[..byte_pos];
        let at_pos = before
            .rmatch_indices('@')
            .find(|(index, _)| {
                let prefix = &before[*index..];
                !prefix[1..].contains(char::is_whitespace)
            })
            .map(|(index, _)| index)
            .unwrap_or(byte_pos);

        let replacement = format!("@{selected} ");
        let after = full[byte_pos..].to_string();
        let mut new_text = full[..at_pos].to_string();
        new_text.push_str(&replacement);
        let new_cursor_byte = new_text.len();
        new_text.push_str(&after);
        textarea_set(&mut self.comment, &new_text);

        let last_line = new_text[..new_cursor_byte]
            .rsplit_once('\n')
            .map(|(_, after)| after)
            .unwrap_or(&new_text[..new_cursor_byte]);
        let cursor_col_chars = last_line.chars().count();
        let cursor_row = new_text[..new_cursor_byte].matches('\n').count();
        self.comment.move_cursor(ratatui_textarea::CursorMove::Jump(
            cursor_row as u16,
            cursor_col_chars as u16,
        ));

        self.mention_active = false;
        self.mention_candidates.clear();
        self.mention_index = 0;
    }

    pub(super) fn update_mention_candidates(&mut self) {
        if let Some(partial) = self.mention_partial() {
            self.mention_candidates = self.collect_mention_candidates(&partial);
            self.mention_index = 0;
            if self.mention_candidates.is_empty() {
                self.mention_active = false;
            }
        } else {
            self.mention_active = false;
            self.mention_candidates.clear();
            self.mention_index = 0;
        }
    }
}
