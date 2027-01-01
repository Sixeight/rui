use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::Modifier,
};

use super::app_support::is_web_url;

/// Clickable region registered explicitly by a widget (for example, URL selector
/// rows whose visible text is truncated or has its scheme stripped).
#[derive(Debug, Clone)]
pub(crate) struct UrlSelectorRowRegion {
    pub(crate) area: Rect,
    pub(crate) item_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClickTarget {
    TopTabPrs,
    TopTabAgents,
    PrListPr(usize),
    PrListGroup(String),
    ReviewBack,
    ReviewOpenCi,
    ReviewOpenComments,
    ReviewOpenCommits,
    FileListConversation,
    FileListDirectory(String),
    FileListFile(usize),
    AgentListSession(usize),
    AgentPanelFocus,
    AgentPanelMenu,
    Key(crossterm::event::KeyCode),
}

#[derive(Default)]
pub(crate) struct ScreenLinkMap {
    area: Rect,
    text: String,
    row_offsets: Vec<usize>,
    col_to_byte: Vec<u32>,
    is_link_styled: Vec<bool>,
    is_boundary_cell: Vec<bool>,
    markdown_links: Vec<(String, String)>,
    url_selector_rows: Vec<UrlSelectorRowRegion>,
    click_regions: Vec<(Rect, ClickTarget)>,
}

impl ScreenLinkMap {
    pub(crate) fn begin_frame(&mut self) {
        self.url_selector_rows.clear();
        self.click_regions.clear();
    }

    pub(crate) fn register_click_region(&mut self, area: Rect, target: ClickTarget) {
        if !area.is_empty() {
            self.click_regions.push((area, target));
        }
    }

    pub(crate) fn click_target_at(&self, column: u16, row: u16) -> Option<ClickTarget> {
        let pos = Position::new(column, row);
        self.click_regions
            .iter()
            .rev()
            .find(|(area, _)| area.contains(pos))
            .map(|(_, target)| target.clone())
    }

    pub(crate) fn register_url_selector_row(&mut self, area: Rect, item_index: usize) {
        if !area.is_empty() {
            self.url_selector_rows
                .push(UrlSelectorRowRegion { area, item_index });
        }
    }

    pub(crate) fn url_selector_item_at(&self, column: u16, row: u16) -> Option<usize> {
        let pos = Position::new(column, row);
        self.url_selector_rows
            .iter()
            .rev()
            .find(|region| region.area.contains(pos))
            .map(|region| region.item_index)
    }

    pub(crate) fn capture_buffer(
        &mut self,
        buffer: &Buffer,
        markdown_links: Vec<(String, String)>,
    ) {
        let area = *buffer.area();
        let width = usize::from(area.width);
        let height = usize::from(area.height);
        let total_cells = width.saturating_mul(height);

        self.area = area;
        self.text.clear();
        self.row_offsets.clear();
        self.col_to_byte.clear();
        self.is_link_styled.clear();
        self.is_boundary_cell.clear();
        self.markdown_links = markdown_links;

        self.row_offsets.reserve(height + 1);
        self.col_to_byte.reserve(total_cells);
        self.is_link_styled.reserve(total_cells);
        self.is_boundary_cell.reserve(total_cells);

        let content = &buffer.content;
        for row_idx in 0..height {
            self.row_offsets.push(self.text.len());
            let mut last_char_byte = self.text.len();
            let mut last_link_styled = false;
            let mut last_boundary = false;

            let row_start = row_idx * width;
            for cell in &content[row_start..row_start + width] {
                if cell.diff_option == ratatui::buffer::CellDiffOption::Skip {
                    self.col_to_byte.push(last_char_byte as u32);
                    self.is_link_styled.push(last_link_styled);
                    self.is_boundary_cell.push(last_boundary);
                    continue;
                }

                let byte_start = self.text.len();
                let symbol = cell.symbol();
                let effective = if symbol.is_empty() { " " } else { symbol };
                self.text.push_str(effective);

                let link_styled = (cell.fg == crate::markdown::LINK_FG
                    || cell.fg == crate::ui::theme::link())
                    && cell.modifier.contains(Modifier::UNDERLINED);
                let boundary =
                    !effective.is_ascii() && effective.chars().any(is_pane_boundary_char);

                self.col_to_byte.push(byte_start as u32);
                self.is_link_styled.push(link_styled);
                self.is_boundary_cell.push(boundary);

                last_char_byte = byte_start;
                last_link_styled = link_styled;
                last_boundary = boundary;
            }
        }
        self.row_offsets.push(self.text.len());
    }

    pub(crate) fn url_at(
        &self,
        column: u16,
        row: u16,
        repo_base_url: Option<&str>,
    ) -> Option<String> {
        if !self.area.contains(Position::new(column, row)) {
            return None;
        }
        let col_idx = usize::from(column - self.area.x);
        let row_idx = usize::from(row - self.area.y);

        if let Some(url) = self.plain_url_at(col_idx, row_idx) {
            return Some(url);
        }

        if self.cell_is_link_styled(col_idx, row_idx) {
            return self.markdown_link_url_at(col_idx, row_idx, repo_base_url);
        }

        None
    }

    fn width(&self) -> usize {
        usize::from(self.area.width)
    }

    fn height(&self) -> usize {
        usize::from(self.area.height)
    }

    fn cell_index(&self, col_idx: usize, row_idx: usize) -> usize {
        row_idx * self.width() + col_idx
    }

    fn cell_is_link_styled(&self, col_idx: usize, row_idx: usize) -> bool {
        self.is_link_styled
            .get(self.cell_index(col_idx, row_idx))
            .copied()
            .unwrap_or(false)
    }

    fn cell_is_boundary(&self, col_idx: usize, row_idx: usize) -> bool {
        self.is_boundary_cell
            .get(self.cell_index(col_idx, row_idx))
            .copied()
            .unwrap_or(false)
    }

    fn row_slice(&self, row_idx: usize) -> &str {
        let start = self.row_offsets[row_idx];
        let end = self.row_offsets[row_idx + 1];
        &self.text[start..end]
    }

    fn col_byte_in_row(&self, col_idx: usize, row_idx: usize) -> usize {
        let row_start = self.row_offsets[row_idx];
        self.col_to_byte[self.cell_index(col_idx, row_idx)] as usize - row_start
    }

    fn col_slice_in_row(&self, row_idx: usize, start_col: usize, end_col: usize) -> &str {
        let width = self.width();
        let row_str = self.row_slice(row_idx);
        if start_col >= end_col || start_col >= width {
            return "";
        }
        let start_byte = self.col_byte_in_row(start_col, row_idx);
        let end_byte = if end_col >= width {
            row_str.len()
        } else {
            self.col_byte_in_row(end_col, row_idx)
        };
        row_str.get(start_byte..end_byte).unwrap_or("")
    }

    fn pane_bounds(&self, col_idx: usize, row_idx: usize) -> (usize, usize) {
        let width = self.width();
        if self.cell_is_boundary(col_idx, row_idx) {
            return (col_idx, col_idx);
        }
        let mut left = col_idx;
        while left > 0 && !self.cell_is_boundary(left - 1, row_idx) {
            left -= 1;
        }
        let mut right = col_idx + 1;
        while right < width && !self.cell_is_boundary(right, row_idx) {
            right += 1;
        }
        (left, right)
    }

    /// Extract a plain URL at `(col_idx, row_idx)`, joining continuation lines
    /// within the same pane when a URL wraps at the right edge of its pane.
    fn plain_url_at(&self, col_idx: usize, row_idx: usize) -> Option<String> {
        let (left, right) = self.pane_bounds(col_idx, row_idx);
        if left >= right {
            return None;
        }

        let segment = self.col_slice_in_row(row_idx, left, right);
        let pane_start_byte = self.col_byte_in_row(left, row_idx);
        let clicked_byte = self
            .col_byte_in_row(col_idx, row_idx)
            .saturating_sub(pane_start_byte);

        // Try wrapped reconstruction across adjacent rows within the same pane.
        if let Some(url) = self.wrapped_plain_url_at(row_idx, left, right, clicked_byte) {
            return Some(url);
        }

        extract_url_at_offset(segment, clicked_byte)
    }

    fn wrapped_plain_url_at(
        &self,
        row_idx: usize,
        left: usize,
        right: usize,
        clicked_byte_in_pane: usize,
    ) -> Option<String> {
        let height = self.height();
        let pane_width = right.saturating_sub(left);
        if pane_width < 8 {
            return None;
        }

        // Walk upward while the previous row in this pane touches its right edge
        // with non-whitespace URL characters and the current row starts with
        // non-whitespace URL continuation characters at the left margin.
        let mut start_row = row_idx;
        let mut steps_up = 0usize;
        while start_row > 0 && steps_up < 8 {
            let prev = start_row - 1;
            if !self.same_pane_rows_continue_url(prev, start_row, left, right) {
                break;
            }
            start_row = prev;
            steps_up += 1;
        }

        let mut end_row = row_idx;
        let mut steps_down = 0usize;
        while end_row + 1 < height && steps_down < 8 {
            let next = end_row + 1;
            if !self.same_pane_rows_continue_url(end_row, next, left, right) {
                break;
            }
            end_row = next;
            steps_down += 1;
        }

        if start_row == end_row {
            return None;
        }

        let mut combined = String::new();
        let mut combined_clicked_offset = None;
        for r in start_row..=end_row {
            let raw = self.col_slice_in_row(r, left, right);
            let trimmed_start = if r == start_row {
                0
            } else {
                raw.len() - raw.trim_start_matches(' ').len()
            };
            let slice = if r < end_row {
                raw[trimmed_start..].trim_end_matches(' ')
            } else {
                &raw[trimmed_start..]
            };
            if r == row_idx {
                if clicked_byte_in_pane < trimmed_start {
                    return None;
                }
                let rel = clicked_byte_in_pane - trimmed_start;
                if rel >= slice.len() {
                    return None;
                }
                combined_clicked_offset = Some(combined.len() + rel);
            }
            combined.push_str(slice);
        }

        extract_url_at_offset(&combined, combined_clicked_offset?)
    }

    fn same_pane_rows_continue_url(
        &self,
        upper: usize,
        lower: usize,
        left: usize,
        right: usize,
    ) -> bool {
        // Ensure neither row has a pane border inside [left, right).
        for c in left..right {
            if self.cell_is_boundary(c, upper) || self.cell_is_boundary(c, lower) {
                return false;
            }
        }
        let upper_slice = self.col_slice_in_row(upper, left, right);
        let lower_slice = self.col_slice_in_row(lower, left, right);

        // Upper row must fill all the way to the right edge of the pane
        // (allowing 1 trailing space only for 1-cell padding before a right box border).
        let upper_trimmed_end = upper_slice.trim_end_matches(' ');
        let trailing_spaces = upper_slice.len().saturating_sub(upper_trimmed_end.len());
        let has_right_border = right < self.width() && self.cell_is_boundary(right, upper);
        let max_trailing = usize::from(has_right_border);
        if trailing_spaces > max_trailing {
            return false;
        }
        let Some(last_ch) = upper_trimmed_end.chars().next_back() else {
            return false;
        };
        if is_url_stop_char(last_ch) {
            return false;
        }

        // Lower row must start (after optional left-gutter spaces) with a valid
        // URL continuation character and not a brand-new scheme or list marker.
        let lower_trimmed_start = lower_slice.trim_start_matches(' ');
        if lower_trimmed_start.starts_with("- ")
            || lower_trimmed_start.starts_with("* ")
            || lower_trimmed_start.starts_with("# ")
        {
            return false;
        }
        let Some(first_ch) = lower_trimmed_start.chars().next() else {
            return false;
        };
        if is_url_stop_char(first_ch) {
            return false;
        }
        let lower_head = lower_trimmed_start
            .get(..8)
            .unwrap_or(lower_trimmed_start)
            .to_ascii_lowercase();
        if lower_head.starts_with("https://") || lower_head.starts_with("http://") {
            return false;
        }

        // Avoid joining unrelated indented blocks: continuation indent must not
        // exceed the upper row's leading indent by more than a small gutter delta.
        let upper_indent = upper_slice.len() - upper_slice.trim_start_matches(' ').len();
        let lower_indent = lower_slice.len() - lower_trimmed_start.len();
        lower_indent <= upper_indent + 12
    }

    fn markdown_link_url_at(
        &self,
        col_idx: usize,
        row_idx: usize,
        repo_base_url: Option<&str>,
    ) -> Option<String> {
        let (left, right) = self.pane_bounds(col_idx, row_idx);
        if left >= right {
            return None;
        }

        let (span_start, span_end) = self.link_styled_span_in_row(row_idx, col_idx, left, right);
        let mut parts = vec![
            self.col_slice_in_row(row_idx, span_start, span_end)
                .to_string(),
        ];

        // Collect wrapped continuation parts above and below when the styled
        // link spans across wrapped lines in the same pane.
        let mut cur_row = row_idx;
        let mut cur_start = span_start;
        while cur_row > 0 && self.is_at_pane_content_start(cur_row, left, cur_start) {
            let prev = cur_row - 1;
            let Some((prev_start, prev_end)) = self.trailing_link_styled_span(prev, left, right)
            else {
                break;
            };
            parts.insert(
                0,
                self.col_slice_in_row(prev, prev_start, prev_end)
                    .to_string(),
            );
            cur_row = prev;
            cur_start = prev_start;
        }

        let mut cur_row = row_idx;
        let mut cur_end = span_end;
        while cur_row + 1 < self.height() && self.is_at_pane_content_end(cur_row, cur_end, right) {
            let next = cur_row + 1;
            let Some((next_start, next_end)) = self.leading_link_styled_span(next, left, right)
            else {
                break;
            };
            parts.push(
                self.col_slice_in_row(next, next_start, next_end)
                    .to_string(),
            );
            cur_row = next;
            cur_end = next_end;
        }

        let joined_space = parts
            .iter()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let joined_tight: String = parts.iter().map(|p| p.trim()).collect();

        if let Some(url) = extract_url_at_offset(&joined_tight, 0) {
            return Some(url);
        }

        for candidate in [&joined_space, &joined_tight] {
            if let Some(url) = self.lookup_markdown_link(candidate, repo_base_url) {
                return Some(url);
            }
        }

        None
    }

    fn link_styled_span_in_row(
        &self,
        row_idx: usize,
        col_idx: usize,
        left: usize,
        right: usize,
    ) -> (usize, usize) {
        let mut start = col_idx;
        while start > left && self.cell_is_link_styled(start - 1, row_idx) {
            start -= 1;
        }
        let mut end = col_idx + 1;
        while end < right && self.cell_is_link_styled(end, row_idx) {
            end += 1;
        }
        (start, end)
    }

    fn is_at_pane_content_start(&self, row_idx: usize, left: usize, span_start: usize) -> bool {
        self.col_slice_in_row(row_idx, left, span_start)
            .chars()
            .all(|c| c == ' ')
    }

    fn is_at_pane_content_end(&self, row_idx: usize, span_end: usize, right: usize) -> bool {
        self.col_slice_in_row(row_idx, span_end, right)
            .chars()
            .all(|c| c == ' ')
    }

    fn trailing_link_styled_span(
        &self,
        row_idx: usize,
        left: usize,
        right: usize,
    ) -> Option<(usize, usize)> {
        let mut end = right;
        while end > left && self.col_slice_in_row(row_idx, end - 1, end) == " " {
            end -= 1;
        }
        if end == left || !self.cell_is_link_styled(end - 1, row_idx) {
            return None;
        }
        let mut start = end - 1;
        while start > left && self.cell_is_link_styled(start - 1, row_idx) {
            start -= 1;
        }
        Some((start, end))
    }

    fn leading_link_styled_span(
        &self,
        row_idx: usize,
        left: usize,
        right: usize,
    ) -> Option<(usize, usize)> {
        let mut start = left;
        while start < right && self.col_slice_in_row(row_idx, start, start + 1) == " " {
            start += 1;
        }
        if start >= right || !self.cell_is_link_styled(start, row_idx) {
            return None;
        }
        let mut end = start + 1;
        while end < right && self.cell_is_link_styled(end, row_idx) {
            end += 1;
        }
        Some((start, end))
    }

    fn lookup_markdown_link(&self, label: &str, repo_base_url: Option<&str>) -> Option<String> {
        let normalized = normalize_ws(label);
        if normalized.is_empty() {
            return None;
        }

        // Exact match first.
        if let Some((_, url)) = self
            .markdown_links
            .iter()
            .find(|(recorded, url)| normalize_ws(recorded) == normalized && is_web_url(url))
        {
            return Some(url.clone());
        }

        // Truncated link label (ending with '…') prefix match.
        if let Some(prefix) = normalized.strip_suffix('…')
            && !prefix.is_empty()
            && let Some((_, url)) = self.markdown_links.iter().find(|(recorded, url)| {
                normalize_ws(recorded).starts_with(prefix) && is_web_url(url)
            })
        {
            return Some(url.clone());
        }

        // Substring match when a multi-line link was partially scrolled off-screen.
        if normalized.chars().count() >= 4
            && let Some((_, url)) = self.markdown_links.iter().find(|(recorded, url)| {
                normalize_ws(recorded).contains(&normalized) && is_web_url(url)
            })
        {
            return Some(url.clone());
        }

        // Issue/PR reference like `#42` or `#42 Title`.
        if let Some(rest) = normalized.strip_prefix('#') {
            let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits_len > 0
                && rest.as_bytes().get(digits_len).is_none_or(|b| *b == b' ')
                && let Some(base) = repo_base_url.filter(|b| is_web_url(b))
            {
                let number = &rest[..digits_len];
                return Some(format!("{}/issues/{number}", base.trim_end_matches('/')));
            }
        }

        None
    }
}

fn normalize_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_pane_boundary_char(ch: char) -> bool {
    matches!(ch, '\u{2500}'..='\u{259F}')
}

fn is_url_stop_char(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || matches!(
            ch,
            '<' | '>'
                | '"'
                | '\''
                | '`'
                | '{'
                | '}'
                | '|'
                | '^'
                | '\\'
                | '\u{2026}'
                | '\u{2500}'..='\u{259F}'
                | '\u{3000}'..='\u{303F}'
                | '\u{FF01}'..='\u{FF0F}'
                | '\u{FF1A}'..='\u{FF20}'
                | '\u{FF3B}'..='\u{FF40}'
                | '\u{FF5B}'..='\u{FF65}'
        )
}

fn is_url_start_boundary(text: &str, byte_index: usize) -> bool {
    let Some(prev) = text[..byte_index].chars().next_back() else {
        return true;
    };
    !prev.is_alphanumeric() && !matches!(prev, '.' | '/' | '-' | '_' | '@' | ':')
}

/// Find a clickable URL covering `byte_offset` in `text`.
///
/// Recognizes `https://...`, `http://...`, `www.<host>.<tld>...`,
/// `localhost:<port>...`, `127.0.0.1:<port>...`, `[::1]:<port>...`, and
/// scheme-less web domains with a path (such as `github.com/owner/repo/pull/1`).
pub(crate) fn extract_url_at_offset(text: &str, byte_offset: usize) -> Option<String> {
    if byte_offset >= text.len() || !text.is_char_boundary(byte_offset) {
        return None;
    }
    let ch = text[byte_offset..].chars().next()?;
    if is_url_stop_char(ch) {
        return None;
    }

    // Isolate the contiguous non-stop token containing `byte_offset`.
    let mut token_start = byte_offset;
    for (idx, c) in text[..byte_offset].char_indices().rev() {
        if is_url_stop_char(c) {
            break;
        }
        token_start = idx;
    }
    let mut token_end = byte_offset;
    for (rel, c) in text[byte_offset..].char_indices() {
        if is_url_stop_char(c) {
            break;
        }
        token_end = byte_offset + rel + c.len_utf8();
    }

    let token = &text[token_start..token_end];
    let rel_offset = byte_offset - token_start;

    // Try explicit http:// or https:// inside the token (handles prefixes like
    // `(https://...)`, `[label](https://...)`, `url=https://...`).
    if let Some(url) = extract_explicit_scheme_url(token, rel_offset) {
        return Some(url);
    }

    // Strip leading wrappers like `(`, `[`, `=`, `,`, `:` to check scheme-less URLs.
    let mut candidate_start = 0;
    for (idx, c) in token.char_indices() {
        if idx > rel_offset {
            break;
        }
        if matches!(c, '(' | '[' | '=' | ',' | ';' | ':') && !token[idx..].starts_with("[::1]:") {
            candidate_start = idx + c.len_utf8();
        } else {
            break;
        }
    }
    let abs_start = token_start + candidate_start;
    if !is_url_start_boundary(text, abs_start) {
        return None;
    }
    let candidate = &token[candidate_start..];
    let rel_in_candidate = rel_offset.checked_sub(candidate_start)?;
    let trimmed = trim_trailing_url_punctuation(candidate);
    if rel_in_candidate >= trimmed.len() {
        return None;
    }

    normalize_schemeless_url(trimmed)
}

fn extract_explicit_scheme_url(token: &str, rel_offset: usize) -> Option<String> {
    let lower = token.to_ascii_lowercase();
    let mut best: Option<(usize, usize, String)> = None;

    for scheme in ["https://", "http://"] {
        let mut search_from = 0;
        while let Some(pos) = lower[search_from..].find(scheme) {
            let start = search_from + pos;
            search_from = start + scheme.len();
            if start > rel_offset {
                break;
            }
            // Ensure scheme isn't embedded in an identifier like `foohttps://`.
            if let Some(prev) = token[..start].chars().next_back()
                && prev.is_ascii_alphanumeric()
            {
                continue;
            }
            let raw = trim_trailing_url_punctuation(&token[start..]);
            let end = start + raw.len();
            if rel_offset >= start && rel_offset < end && has_valid_authority(&raw[scheme.len()..])
            {
                let normalized = format!("{scheme}{}", &raw[scheme.len()..]);
                if is_web_url(&normalized)
                    && best
                        .as_ref()
                        .is_none_or(|(b_start, _, _)| start >= *b_start)
                {
                    best = Some((start, end, normalized));
                }
            }
        }
    }

    best.map(|(_, _, url)| url)
}

fn trim_trailing_url_punctuation(raw: &str) -> &str {
    let mut s = raw;
    while let Some(last) = s.chars().next_back() {
        let should_trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => s.matches(')').count() > s.matches('(').count(),
            ']' => s.matches(']').count() > s.matches('[').count(),
            '}' => s.matches('}').count() > s.matches('{').count(),
            _ => false,
        };
        if should_trim {
            s = &s[..s.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    s
}

fn has_valid_authority(after_scheme: &str) -> bool {
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return false;
    }
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty() {
        return false;
    }
    if let Some(rest) = host_port.strip_prefix('[') {
        return rest.contains(']');
    }
    let host = host_port.split(':').next().unwrap_or("");
    !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
        && host.chars().any(|c| c.is_ascii_alphanumeric())
}

fn normalize_schemeless_url(candidate: &str) -> Option<String> {
    let lower = candidate.to_ascii_lowercase();

    // localhost:<port>[/...], 127.0.0.1:<port>[/...], [::1]:<port>[/...]
    for prefix in ["localhost:", "127.0.0.1:", "[::1]:"] {
        if lower.starts_with(prefix) {
            let after_colon = &candidate[prefix.len()..];
            let port_len = after_colon.bytes().take_while(u8::is_ascii_digit).count();
            if (1..=5).contains(&port_len)
                && after_colon
                    .as_bytes()
                    .get(port_len)
                    .is_none_or(|b| matches!(b, b'/' | b'?' | b'#'))
            {
                let url = format!("http://{candidate}");
                return is_web_url(&url).then_some(url);
            }
        }
    }

    // www.<domain>.<tld>[/...]
    if lower.starts_with("www.") {
        let host = candidate.split(['/', '?', '#']).next().unwrap_or("");
        let host_no_port = host.split(':').next().unwrap_or("");
        if is_valid_domain(host_no_port) {
            let url = format!("https://{candidate}");
            return is_web_url(&url).then_some(url);
        }
    }

    // Bare web domain with a non-empty path: e.g. github.com/owner/repo/pull/1
    let (host_port, rest) = candidate.split_once('/')?;
    if rest.is_empty() {
        return None;
    }
    let host = host_port.split(':').next().unwrap_or("");
    if is_common_web_domain(host) {
        let url = format!("https://{candidate}");
        return is_web_url(&url).then_some(url);
    }

    None
}

fn is_valid_domain(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let Some(tld) = labels.last() else {
        return false;
    };
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn is_common_web_domain(host: &str) -> bool {
    // Reject uppercase/mixed-case identifiers (e.g. `Foo.Com/bar`) in code.
    if !host
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return false;
    }
    if !is_valid_domain(host) {
        return false;
    }
    let Some(tld) = host.rsplit('.').next() else {
        return false;
    };
    matches!(
        tld,
        "com"
            | "org"
            | "net"
            | "edu"
            | "gov"
            | "dev"
            | "app"
            | "ai"
            | "io"
            | "co"
            | "jp"
            | "uk"
            | "de"
            | "fr"
            | "ca"
            | "au"
            | "info"
            | "me"
            | "gg"
            | "xyz"
            | "so"
            | "page"
            | "site"
            | "cloud"
            | "tech"
            | "run"
            | "tools"
            | "codes"
            | "build"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Style;

    #[test]
    fn extract_url_at_offset_handles_http_https_and_punctuation() {
        let line = "See (https://en.wikipedia.org/wiki/Rust_(programming_language)). Next";
        let start = line.find("https://").unwrap();
        let end_of_url = line.find(")).").unwrap() + 1;
        assert_eq!(
            extract_url_at_offset(line, start).as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(programming_language)")
        );
        assert_eq!(
            extract_url_at_offset(line, end_of_url - 1).as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(programming_language)")
        );
        // Clicking outer closing paren or trailing period does not trigger.
        assert_eq!(extract_url_at_offset(line, end_of_url), None);
        assert_eq!(extract_url_at_offset(line, end_of_url + 1), None);
        assert_eq!(extract_url_at_offset(line, 0), None);
    }

    #[test]
    fn extract_url_at_offset_handles_japanese_context_and_iris() {
        let line = "「https://ja.wikipedia.org/wiki/日本語」を参照";
        let start = line.find("https://").unwrap();
        let jp = line.find("日本").unwrap();
        assert_eq!(
            extract_url_at_offset(line, start).as_deref(),
            Some("https://ja.wikipedia.org/wiki/日本語")
        );
        assert_eq!(
            extract_url_at_offset(line, jp).as_deref(),
            Some("https://ja.wikipedia.org/wiki/日本語")
        );
        assert_eq!(extract_url_at_offset(line, 0), None);
    }

    #[test]
    fn extract_url_at_offset_handles_schemeless_urls_without_code_false_positives() {
        assert_eq!(
            extract_url_at_offset("visit www.example.com/docs.", 8).as_deref(),
            Some("https://www.example.com/docs")
        );
        assert_eq!(
            extract_url_at_offset("running on localhost:3000/api?x=1", 15).as_deref(),
            Some("http://localhost:3000/api?x=1")
        );
        assert_eq!(
            extract_url_at_offset("open 127.0.0.1:8080/health", 10).as_deref(),
            Some("http://127.0.0.1:8080/health")
        );
        assert_eq!(
            extract_url_at_offset("PR github.com/owner/repo/pull/42 ready", 10).as_deref(),
            Some("https://github.com/owner/repo/pull/42")
        );

        // Code and file paths must never be mistaken for URLs.
        for non_url in [
            "src/main.rs",
            "README.md",
            "self.config.files",
            "foo.rs/bar",
            "user@github.com/owner/repo",
            "path/github.com/owner/repo",
            "https://",
        ] {
            for (idx, _) in non_url.char_indices() {
                assert_eq!(
                    extract_url_at_offset(non_url, idx),
                    None,
                    "unexpected URL match for {non_url:?} at byte {idx}"
                );
            }
        }
    }

    #[test]
    fn screen_link_map_joins_pane_wrapped_urls_and_respects_borders() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 3));
        let rows = [
            "│https://github.com/owner/re│x",
            "│po/pull/12345              │y",
            "│plain line                 │z",
        ];
        for (y, row) in rows.iter().enumerate() {
            buf.set_string(0, y as u16, row, Style::default());
        }
        let mut map = ScreenLinkMap::default();
        map.capture_buffer(&buf, Vec::new());

        assert_eq!(
            map.url_at(5, 0, None).as_deref(),
            Some("https://github.com/owner/repo/pull/12345")
        );
        assert_eq!(
            map.url_at(4, 1, None).as_deref(),
            Some("https://github.com/owner/repo/pull/12345")
        );
        assert_eq!(map.url_at(29, 0, None), None);
        assert_eq!(map.url_at(5, 2, None), None);
    }

    #[test]
    fn screen_link_map_resolves_markdown_styled_links_and_issue_refs() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 2));
        let link_style = Style::default()
            .fg(crate::markdown::LINK_FG)
            .add_modifier(Modifier::UNDERLINED);
        buf.set_string(0, 0, "See ", Style::default());
        buf.set_string(4, 0, "Design Doc", link_style);
        buf.set_string(14, 0, " and ", Style::default());
        buf.set_string(19, 0, "#42", link_style);

        let mut map = ScreenLinkMap::default();
        map.capture_buffer(
            &buf,
            vec![("Design Doc".into(), "https://example.com/design".into())],
        );

        assert_eq!(
            map.url_at(6, 0, Some("https://github.com/acme/rocket"))
                .as_deref(),
            Some("https://example.com/design")
        );
        assert_eq!(
            map.url_at(20, 0, Some("https://github.com/acme/rocket"))
                .as_deref(),
            Some("https://github.com/acme/rocket/issues/42")
        );
        assert_eq!(
            map.url_at(1, 0, Some("https://github.com/acme/rocket")),
            None
        );
    }
}
