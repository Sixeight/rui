//! Wrapping layout for the multi-line text inputs (comment / review body /
//! merge message).
//!
//! The forms need the same wrapping answered in three places that cannot share
//! a renderer: the popup sizing code runs *before* the input is drawn, the
//! renderer draws it, and the key handlers move the cursor after it. So the
//! wrapping lives here as pure functions over `(text, width)` and everything
//! else is built on top.
//!
//! Positions are char offsets, matching `ratatui_textarea::TextArea::cursor()`.
//! Display width only enters at the last step, when a caret column is needed.

use unicode_width::UnicodeWidthChar;

/// One rendered row: the char range `start..end` of logical line `logical`.
///
/// The rows of a logical line are contiguous and cover it completely
/// (`end` == the next row's `start`, the last one ends at the line length), so
/// every cursor position has exactly one row that can hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VisualRow {
    pub logical: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VisualMove {
    Up,
    Down,
    LineStart,
    LineEnd,
}

/// `unicode_width` answers `None` for control chars — including the tab that
/// arrives with any pasted or `$EDITOR`-written indentation. Charging it a
/// column keeps the row from overflowing the area, which would truncate the tail
/// instead of wrapping it. Combining marks answer `Some(0)` and stay free.
fn char_width(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(1)
}

fn text_width(chars: &[char]) -> usize {
    chars.iter().copied().map(char_width).sum()
}

/// Whether a row may start between these two chars. Deliberately coarser than
/// UAX#14: break after a space or an ASCII hyphen, and on either side of a wide
/// char (which is what makes Japanese wrap at all, since it has no spaces).
fn can_break_between(prev: char, next: char) -> bool {
    prev == ' ' || prev == '\t' || prev == '-' || char_width(prev) >= 2 || char_width(next) >= 2
}

/// Wrap every line to `width` display columns.
///
/// A word longer than the whole width falls back to breaking by column, and an
/// empty line still produces one row. `width == 0` means "do not wrap" rather
/// than looping forever.
pub(crate) fn wrap_layout(lines: &[&str], width: usize) -> Vec<VisualRow> {
    let mut rows = Vec::new();

    for (logical, line) in lines.iter().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        if width == 0 || chars.is_empty() {
            rows.push(VisualRow {
                logical,
                start: 0,
                end: chars.len(),
            });
            continue;
        }

        let mut start = 0usize;
        let mut i = 0usize;
        let mut used = 0usize;
        let mut last_break: Option<usize> = None;

        while i < chars.len() {
            let cw = char_width(chars[i]);
            // A row always takes at least one char, so a char wider than the
            // whole width overflows instead of stalling.
            if used + cw > width && i > start {
                let brk = last_break.filter(|b| *b > start).unwrap_or(i);
                rows.push(VisualRow {
                    logical,
                    start,
                    end: brk,
                });
                start = brk;
                used = text_width(&chars[start..i]);
                last_break = None;
                continue;
            }

            used += cw;
            i += 1;
            if i < chars.len() && can_break_between(chars[i - 1], chars[i]) {
                last_break = Some(i);
            }
        }

        rows.push(VisualRow {
            logical,
            start,
            end: chars.len(),
        });
    }

    rows
}

/// Height for an input holding `text`, clamped into `min..=max`.
///
/// Popup sizing runs before anything is drawn, so it counts wrapped rows here
/// rather than measuring a widget.
pub(crate) fn body_height(text: &str, width: usize, min: u16, max: u16) -> u16 {
    let lines: Vec<&str> = text.split('\n').collect();
    let rows = wrap_layout(&lines, width).len();
    u16::try_from(rows)
        .unwrap_or(u16::MAX)
        .clamp(min, max.max(min))
}

fn is_last_row_of_line(rows: &[VisualRow], idx: usize) -> bool {
    rows.get(idx + 1)
        .is_none_or(|next| next.logical != rows[idx].logical)
}

/// The furthest cursor position that still renders inside row `idx`.
///
/// For a wrapped row the position just past its last char is also the start of
/// the next row, so landing there would look like a jump down a line — stop on
/// the row's last cell instead. The final row of a line has no next row, so its
/// end is reachable.
fn row_end_cursor(rows: &[VisualRow], idx: usize) -> usize {
    let row = rows[idx];
    if is_last_row_of_line(rows, idx) {
        row.end
    } else {
        row.end.saturating_sub(1).max(row.start)
    }
}

fn line_chars(lines: &[&str], logical: usize) -> Vec<char> {
    lines
        .get(logical)
        .map_or_else(Vec::new, |l| l.chars().collect())
}

/// `(logical row, char col)` → `(row index, display column)`.
pub(crate) fn to_visual(
    rows: &[VisualRow],
    lines: &[&str],
    cursor: (usize, usize),
) -> (usize, usize) {
    let (logical, col) = cursor;
    let chars = line_chars(lines, logical);
    let col = col.min(chars.len());

    let mut fallback = 0usize;
    for (idx, row) in rows.iter().enumerate() {
        if row.logical != logical {
            continue;
        }
        fallback = idx;
        // `col == row.end` belongs to the next row, which starts there — except
        // on the last row of the line, where there is no next row.
        if col < row.end || (col == row.end && is_last_row_of_line(rows, idx)) {
            return (idx, text_width(&chars[row.start..col]));
        }
    }

    let row = rows.get(fallback).copied().unwrap_or(VisualRow {
        logical,
        start: 0,
        end: chars.len(),
    });
    (
        fallback,
        text_width(&chars[row.start..row.end.min(chars.len())]),
    )
}

/// `(row index, display column)` → `(logical row, char col)`, staying inside
/// the requested row.
pub(crate) fn to_logical(
    rows: &[VisualRow],
    lines: &[&str],
    vrow: usize,
    target_col: usize,
) -> (usize, usize) {
    if rows.is_empty() {
        return (0, 0);
    }
    let idx = vrow.min(rows.len() - 1);
    let row = rows[idx];
    let chars = line_chars(lines, row.logical);
    let limit = row_end_cursor(rows, idx);

    let mut col = row.start;
    let mut width = 0usize;
    while col < limit {
        let cw = char_width(chars[col]);
        if width + cw > target_col {
            break;
        }
        width += cw;
        col += 1;
    }

    (row.logical, col)
}

/// Move the cursor by visual rows instead of logical lines.
///
/// `desired_col` is the sticky column a caller may remember across moves;
/// today every caller passes `None`.
pub(crate) fn visual_move(
    lines: &[String],
    cursor: (usize, usize),
    width: usize,
    m: VisualMove,
    desired_col: Option<usize>,
) -> (usize, usize) {
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let rows = wrap_layout(&borrowed, width);
    if rows.is_empty() {
        return cursor;
    }
    let (vrow, vcol) = to_visual(&rows, &borrowed, cursor);

    match m {
        VisualMove::Up => {
            if vrow == 0 {
                return cursor;
            }
            to_logical(&rows, &borrowed, vrow - 1, desired_col.unwrap_or(vcol))
        }
        VisualMove::Down => {
            if vrow + 1 >= rows.len() {
                return cursor;
            }
            to_logical(&rows, &borrowed, vrow + 1, desired_col.unwrap_or(vcol))
        }
        VisualMove::LineStart => (rows[vrow].logical, rows[vrow].start),
        VisualMove::LineEnd => (rows[vrow].logical, row_end_cursor(&rows, vrow)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_texts(text: &str, width: usize) -> Vec<String> {
        let lines: Vec<&str> = text.split('\n').collect();
        wrap_layout(&lines, width)
            .into_iter()
            .map(|row| {
                lines[row.logical]
                    .chars()
                    .skip(row.start)
                    .take(row.end - row.start)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn wrap_layout_breaks_at_word_boundaries() {
        assert_eq!(
            row_texts("the quick brown fox", 10),
            vec!["the quick ", "brown fox"]
        );
    }

    #[test]
    fn wrap_layout_breaks_inside_a_word_longer_than_the_width() {
        assert_eq!(row_texts("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn wrap_layout_breaks_wide_chars_anywhere() {
        assert_eq!(row_texts("あいう", 4), vec!["あい", "う"]);
    }

    /// Rows are the only map from a cursor position to a screen cell, so a gap
    /// would leave some position unreachable.
    #[test]
    fn wrap_layout_covers_every_char_without_gaps() {
        let text = "a long line with 日本語 and averyveryverylongtoken here\nsecond";
        let lines: Vec<&str> = text.split('\n').collect();
        let rows = wrap_layout(&lines, 12);

        let mut expected_logical = 0usize;
        let mut expected_start = 0usize;
        for row in &rows {
            if row.logical != expected_logical {
                assert_eq!(
                    expected_start,
                    lines[expected_logical].chars().count(),
                    "line {expected_logical} was not covered to its end"
                );
                expected_logical = row.logical;
                expected_start = 0;
            }
            assert_eq!(row.start, expected_start, "gap before {row:?}");
            assert!(row.end > row.start || row.start == 0, "empty row {row:?}");
            expected_start = row.end;
        }
        assert_eq!(expected_logical, lines.len() - 1);
        assert_eq!(expected_start, lines[expected_logical].chars().count());
    }

    #[test]
    fn wrap_layout_keeps_trailing_spaces_in_the_preceding_row() {
        assert_eq!(row_texts("ab  cd", 4), vec!["ab  ", "cd"]);
    }

    #[test]
    fn wrap_layout_keeps_one_row_for_an_empty_line() {
        let lines = vec!["", "a"];
        assert_eq!(wrap_layout(&lines, 8).len(), 2);
    }

    #[test]
    fn wrap_layout_with_zero_width_does_not_loop() {
        let lines = vec!["anything at all"];
        assert_eq!(wrap_layout(&lines, 0).len(), 1);
    }

    #[test]
    fn body_height_grows_with_wrapped_rows() {
        assert_eq!(body_height("the quick brown fox", 10, 3, 8), 3);
        assert!(body_height(&"word ".repeat(20), 10, 3, 8) > 3);
    }

    #[test]
    fn body_height_clamps_to_min_and_max() {
        assert_eq!(body_height("", 10, 3, 8), 3);
        assert_eq!(body_height(&"word ".repeat(100), 10, 3, 8), 8);
    }

    #[test]
    fn to_visual_places_a_cursor_at_a_break_offset_on_the_next_row() {
        let lines = vec!["the quick brown fox"];
        let rows = wrap_layout(&lines, 10);

        assert_eq!(to_visual(&rows, &lines, (0, 10)), (1, 0));
    }

    #[test]
    fn to_visual_places_the_end_of_line_cursor_on_the_last_row() {
        let lines = vec!["the quick brown fox"];
        let rows = wrap_layout(&lines, 10);

        assert_eq!(to_visual(&rows, &lines, (0, 19)), (1, 9));
    }

    #[test]
    fn to_visual_and_to_logical_round_trip() {
        let lines = vec!["the quick brown fox jumps", "日本語のコメントを書く", ""];
        let rows = wrap_layout(&lines, 8);

        for (logical, line) in lines.iter().enumerate() {
            for col in 0..=line.chars().count() {
                let (vrow, vcol) = to_visual(&rows, &lines, (logical, col));
                let back = to_logical(&rows, &lines, vrow, vcol);
                assert_eq!(
                    back,
                    (logical, col),
                    "round trip failed for {logical}:{col} via {vrow}:{vcol}"
                );
            }
        }
    }

    #[test]
    fn visual_move_down_stays_inside_a_wrapped_logical_line() {
        let lines = vec!["the quick brown fox".to_string()];

        let moved = visual_move(&lines, (0, 0), 10, VisualMove::Down, None);

        assert_eq!(moved, (0, 10));
    }

    #[test]
    fn visual_move_up_returns_into_the_previous_wrapped_row() {
        let lines = vec!["the quick brown fox".to_string()];

        let moved = visual_move(&lines, (0, 12), 10, VisualMove::Up, None);

        assert_eq!(moved, (0, 2));
    }

    #[test]
    fn visual_move_line_start_and_end_stay_on_the_visual_row() {
        let lines = vec!["the quick brown fox".to_string()];

        assert_eq!(
            visual_move(&lines, (0, 12), 10, VisualMove::LineStart, None),
            (0, 10)
        );
        // Row 0 is "the quick "; its end trims back to the space so the caret
        // does not render on the next row.
        assert_eq!(
            visual_move(&lines, (0, 2), 10, VisualMove::LineEnd, None),
            (0, 9)
        );
        assert_eq!(
            visual_move(&lines, (0, 12), 10, VisualMove::LineEnd, None),
            (0, 19)
        );
    }

    #[test]
    fn visual_move_stops_at_the_first_and_last_row() {
        let lines = vec!["one".to_string(), "two".to_string()];

        assert_eq!(
            visual_move(&lines, (0, 1), 10, VisualMove::Up, None),
            (0, 1)
        );
        assert_eq!(
            visual_move(&lines, (1, 1), 10, VisualMove::Down, None),
            (1, 1)
        );
    }

    #[test]
    fn visual_move_crosses_into_the_next_logical_line() {
        let lines = vec!["one".to_string(), "two".to_string()];

        assert_eq!(
            visual_move(&lines, (0, 1), 10, VisualMove::Down, None),
            (1, 1)
        );
    }

    /// Inputs that have historically broken wrapping code: zero-width joiners,
    /// combining marks, tabs, whitespace-only lines, tokens longer than the
    /// width, and a line far longer than any terminal.
    fn hostile_texts() -> Vec<String> {
        let mut texts: Vec<String> = vec![
            String::new(),
            "\n".into(),
            "\n\n\n".into(),
            "a".into(),
            "ab  cd".into(),
            "the quick brown fox".into(),
            "trailing spaces   here".into(),
            "     ".into(),
            "  \n  \n".into(),
            "\ttab\tsep\t".into(),
            "-dash-separated-words-".into(),
            "supercalifragilisticexpialidocious".into(),
            "e\u{301}cole a\u{301}\u{301}\u{301}b".into(),
            "\u{200b}zero width space".into(),
            "\u{1F389} party \u{1F389}".into(),
            "\u{1F468}\u{200d}\u{1F469}\u{200d}\u{1F467} fam".into(),
            "あいうえお かきくけこ".into(),
            "mix あaいbうc".into(),
            "one\ntwo three four\n\nfive".into(),
        ];
        texts.push("x".repeat(300));
        texts.push("word ".repeat(60));
        texts
    }

    /// Widths worth trying: the degenerate 0 and 1, a few narrow ones where
    /// wrapping happens on nearly every char, and a width nothing wraps at.
    const HOSTILE_WIDTHS: [usize; 9] = [0, 1, 2, 3, 4, 5, 8, 13, 400];

    #[test]
    fn wrap_layout_covers_every_line_contiguously_for_hostile_inputs() {
        for text in hostile_texts() {
            let lines: Vec<&str> = text.split('\n').collect();
            for width in HOSTILE_WIDTHS {
                let rows = wrap_layout(&lines, width);
                let ctx = format!("text={text:?} width={width}");

                assert!(
                    rows.windows(2).all(|w| w[1].logical >= w[0].logical),
                    "{ctx}: rows are not in logical order: {rows:?}"
                );
                for (logical, line) in lines.iter().enumerate() {
                    let len = line.chars().count();
                    let mine: Vec<&VisualRow> =
                        rows.iter().filter(|r| r.logical == logical).collect();

                    assert!(!mine.is_empty(), "{ctx}: line {logical} produced no row");
                    assert_eq!(
                        mine[0].start, 0,
                        "{ctx}: line {logical} does not start at 0"
                    );
                    assert_eq!(
                        mine[mine.len() - 1].end,
                        len,
                        "{ctx}: line {logical} is not covered to its end"
                    );
                    for pair in mine.windows(2) {
                        assert_eq!(
                            pair[0].end, pair[1].start,
                            "{ctx}: gap or overlap between {:?} and {:?}",
                            pair[0], pair[1]
                        );
                    }
                    if len > 0 {
                        for row in &mine {
                            assert!(row.end > row.start, "{ctx}: empty row {row:?}");
                        }
                    }
                }
            }
        }
    }

    /// A row may only be wider than the requested width when it holds a single
    /// char that does not fit at all, otherwise the caret column can leave the
    /// area.
    #[test]
    fn wrap_layout_only_exceeds_the_width_for_a_single_oversized_char() {
        for text in hostile_texts() {
            let lines: Vec<&str> = text.split('\n').collect();
            for width in HOSTILE_WIDTHS.into_iter().filter(|w| *w > 0) {
                let rows = wrap_layout(&lines, width);
                for row in &rows {
                    let chars: Vec<char> = lines[row.logical].chars().collect();
                    let rendered = text_width(&chars[row.start..row.end]);
                    if rendered > width {
                        assert_eq!(
                            row.end - row.start,
                            1,
                            "text={text:?} width={width}: row {row:?} renders {rendered} columns"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn to_visual_never_leaves_the_rendered_width_of_its_row() {
        for text in hostile_texts() {
            let lines: Vec<&str> = text.split('\n').collect();
            for width in HOSTILE_WIDTHS {
                let rows = wrap_layout(&lines, width);
                for (logical, line) in lines.iter().enumerate() {
                    let chars: Vec<char> = line.chars().collect();
                    for col in 0..=chars.len() {
                        let (vrow, vcol) = to_visual(&rows, &lines, (logical, col));
                        let row = rows[vrow];
                        assert_eq!(
                            row.logical, logical,
                            "text={text:?} width={width}: {logical}:{col} landed on row {row:?}"
                        );
                        let rendered = text_width(&chars[row.start..row.end]);
                        assert!(
                            vcol <= rendered,
                            "text={text:?} width={width}: {logical}:{col} -> column {vcol} \
                             but row {row:?} only renders {rendered} columns"
                        );
                    }
                }
            }
        }
    }

    /// Zero-width chars make display columns non-unique, so an exact round trip
    /// cannot hold everywhere. What must hold is that `to_logical` answers with
    /// a position on the row it was asked about — otherwise Up/Down would land
    /// on a different row than the one they aimed at.
    #[test]
    fn to_logical_stays_on_the_row_to_visual_reported() {
        for text in hostile_texts() {
            let lines: Vec<&str> = text.split('\n').collect();
            for width in HOSTILE_WIDTHS {
                let rows = wrap_layout(&lines, width);
                for (logical, line) in lines.iter().enumerate() {
                    for col in 0..=line.chars().count() {
                        let (vrow, vcol) = to_visual(&rows, &lines, (logical, col));
                        let back = to_logical(&rows, &lines, vrow, vcol);
                        let ctx = format!("text={text:?} width={width} {logical}:{col}");

                        assert_eq!(back.0, logical, "{ctx}: changed logical line: {back:?}");
                        assert!(
                            back.1 >= rows[vrow].start && back.1 <= rows[vrow].end,
                            "{ctx}: {back:?} is outside row {:?}",
                            rows[vrow]
                        );
                        assert_eq!(
                            to_visual(&rows, &lines, back).0,
                            vrow,
                            "{ctx}: {back:?} renders on another row"
                        );
                        let again =
                            to_logical(&rows, &lines, vrow, to_visual(&rows, &lines, back).1);
                        assert_eq!(
                            again, back,
                            "{ctx}: not idempotent: {back:?} then {again:?}"
                        );
                    }
                }
            }
        }
    }

    /// The exact round trip, over inputs where it can hold: no zero-width chars
    /// and no run of two whitespaces that a row could end on.
    #[test]
    fn to_visual_and_to_logical_round_trip_exactly_without_zero_width_chars() {
        let texts = [
            "the quick brown fox jumps over the lazy dog",
            "日本語のコメントを書くときの折り返し",
            "mix あaいbうc dえeお",
            "-dash-separated-words-here-",
            "supercalifragilisticexpialidocious",
            "one\ntwo three four\n\nfive",
            "",
        ];
        for text in texts {
            let lines: Vec<&str> = text.split('\n').collect();
            for width in HOSTILE_WIDTHS {
                let rows = wrap_layout(&lines, width);
                for (logical, line) in lines.iter().enumerate() {
                    for col in 0..=line.chars().count() {
                        let (vrow, vcol) = to_visual(&rows, &lines, (logical, col));
                        assert_eq!(
                            to_logical(&rows, &lines, vrow, vcol),
                            (logical, col),
                            "text={text:?} width={width}: {logical}:{col} \
                             round tripped through {vrow}:{vcol}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn visual_move_up_and_down_travel_exactly_one_visual_row() {
        for text in hostile_texts() {
            let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
            let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
            for width in HOSTILE_WIDTHS {
                let rows = wrap_layout(&borrowed, width);
                for (logical, line) in borrowed.iter().enumerate() {
                    for col in 0..=line.chars().count() {
                        let (vrow, _) = to_visual(&rows, &borrowed, (logical, col));
                        let ctx = format!("text={text:?} width={width} {logical}:{col} row {vrow}");

                        let up = visual_move(&lines, (logical, col), width, VisualMove::Up, None);
                        if vrow == 0 {
                            assert_eq!(up, (logical, col), "{ctx}: moved up off the first row");
                        } else {
                            assert_eq!(
                                to_visual(&rows, &borrowed, up).0,
                                vrow - 1,
                                "{ctx}: up went to {up:?}"
                            );
                        }

                        let down =
                            visual_move(&lines, (logical, col), width, VisualMove::Down, None);
                        if vrow + 1 >= rows.len() {
                            assert_eq!(down, (logical, col), "{ctx}: moved down off the last row");
                        } else {
                            assert_eq!(
                                to_visual(&rows, &borrowed, down).0,
                                vrow + 1,
                                "{ctx}: down went to {down:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn visual_move_line_start_and_end_never_leave_the_current_visual_row() {
        for text in hostile_texts() {
            let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
            let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
            for width in HOSTILE_WIDTHS {
                let rows = wrap_layout(&borrowed, width);
                for (logical, line) in borrowed.iter().enumerate() {
                    for col in 0..=line.chars().count() {
                        let (vrow, _) = to_visual(&rows, &borrowed, (logical, col));
                        let ctx = format!("text={text:?} width={width} {logical}:{col} row {vrow}");

                        let start =
                            visual_move(&lines, (logical, col), width, VisualMove::LineStart, None);
                        assert_eq!(
                            to_visual(&rows, &borrowed, start),
                            (vrow, 0),
                            "{ctx}: LineStart went to {start:?}"
                        );

                        let end =
                            visual_move(&lines, (logical, col), width, VisualMove::LineEnd, None);
                        assert_eq!(
                            to_visual(&rows, &borrowed, end).0,
                            vrow,
                            "{ctx}: LineEnd went to {end:?}"
                        );
                        assert!(
                            end.1 >= rows[vrow].start && end.1 <= rows[vrow].end,
                            "{ctx}: LineEnd {end:?} is outside row {:?}",
                            rows[vrow]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn body_height_is_the_clamped_wrapped_row_count() {
        for text in hostile_texts() {
            let lines: Vec<&str> = text.split('\n').collect();
            for width in HOSTILE_WIDTHS {
                let rows = wrap_layout(&lines, width);
                let expected = u16::try_from(rows.len()).unwrap().clamp(3, 8);
                assert_eq!(
                    body_height(&text, width, 3, 8),
                    expected,
                    "text={text:?} width={width}: sizing disagrees with the drawn rows"
                );
            }
        }
    }

    #[test]
    fn body_height_stays_inside_its_bounds_and_survives_min_above_max() {
        for text in hostile_texts() {
            for width in HOSTILE_WIDTHS {
                for (min, max) in [(0u16, 0u16), (3, 8), (5, 5), (0, 1), (1, u16::MAX)] {
                    let h = body_height(&text, width, min, max);
                    assert!(
                        h >= min && h <= max,
                        "text={text:?} width={width} min={min} max={max} -> {h}"
                    );
                }
                // An inverted range must not panic; min wins.
                assert_eq!(body_height(&text, width, 8, 3), 8);
                assert_eq!(body_height(&text, width, 1, 0), 1);
            }
        }
    }

    #[test]
    fn the_layout_helpers_survive_degenerate_arguments() {
        assert!(wrap_layout(&[], 10).is_empty());
        assert!(wrap_layout(&[], 0).is_empty());
        assert_eq!(to_visual(&[], &[], (0, 0)), (0, 0));
        assert_eq!(to_logical(&[], &[], 0, 0), (0, 0));
        assert_eq!(to_logical(&[], &[], 7, 9), (0, 0));
        assert_eq!(visual_move(&[], (0, 0), 10, VisualMove::Down, None), (0, 0));
        assert_eq!(
            visual_move(&[], (3, 7), 0, VisualMove::LineEnd, None),
            (3, 7)
        );

        // Out of range cursors and rows clamp instead of panicking.
        let lines = vec!["ab"];
        let rows = wrap_layout(&lines, 4);
        assert_eq!(to_visual(&rows, &lines, (0, 99)), (0, 2));
        assert_eq!(to_visual(&rows, &lines, (9, 9)), (0, 0));
        assert_eq!(to_logical(&rows, &lines, 99, 99), (0, 2));

        // Width 0 means "do not wrap", one row per line, whatever the content.
        let wide = vec!["あいう", "", "x"];
        assert_eq!(wrap_layout(&wide, 0).len(), 3);
    }

    /// The sticky column argument, which no caller passes yet: it must win over
    /// the caret's current column.
    #[test]
    fn visual_move_honours_a_desired_column() {
        let lines = vec!["the quick brown fox".to_string()];

        assert_eq!(
            visual_move(&lines, (0, 12), 10, VisualMove::Up, Some(0)),
            (0, 0)
        );
        assert_eq!(
            visual_move(&lines, (0, 2), 10, VisualMove::Down, Some(4)),
            (0, 14)
        );
    }

    /// Every cell of a row must be reachable, whitespace included.
    #[test]
    fn to_logical_reaches_every_column_of_a_whitespace_only_row() {
        let lines = vec!["     "];
        let rows = wrap_layout(&lines, 4);

        assert_eq!(to_visual(&rows, &lines, (0, 3)), (0, 3));
        assert_eq!(to_logical(&rows, &lines, 0, 3), (0, 3));
    }

    /// The furthest position that still renders inside a wrapped row is
    /// `row.end - 1`, so End never walks the caret backwards.
    #[test]
    fn visual_move_line_end_does_not_move_the_caret_backwards() {
        let lines = vec!["     ".to_string()];

        // Row 0 is columns 0..4, all spaces. End from column 2 lands on 0.
        assert_eq!(
            visual_move(&lines, (0, 2), 4, VisualMove::LineEnd, None),
            (0, 3)
        );
    }

    /// Tabs reach the buffer through paste (`handle_paste` only normalizes
    /// newlines) and through the `$EDITOR` round trip, and the renderer spends a
    /// cell on each, so the layout has to charge for them too.
    #[test]
    fn wrap_layout_counts_a_tab_as_at_least_one_column() {
        let lines = vec!["\t\t\tabcdef"];
        let rows = wrap_layout(&lines, 6);

        // Nine chars are packed into a six column row.
        assert!(rows.len() > 1, "tabs did not force a wrap: {rows:?}");
    }
}
