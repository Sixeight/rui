use crate::types::{DiffHunk, DiffLine, parse_hunk_header};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ContextExpandDirection {
    /// Expanded upward immediately above a hunk header.
    Above,
    /// Expanded downward immediately below a hunk (into the gap before the next hunk, or the file tail).
    Below,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContextExpandTarget {
    pub hunk_idx: usize,
    pub direction: ContextExpandDirection,
}

impl ContextExpandTarget {
    pub const fn above(hunk_idx: usize) -> Self {
        Self {
            hunk_idx,
            direction: ContextExpandDirection::Above,
        }
    }

    pub const fn below(hunk_idx: usize) -> Self {
        Self {
            hunk_idx,
            direction: ContextExpandDirection::Below,
        }
    }

    pub const fn opposite(self) -> Self {
        Self {
            hunk_idx: self.hunk_idx,
            direction: match self.direction {
                ContextExpandDirection::Above => ContextExpandDirection::Below,
                ContextExpandDirection::Below => ContextExpandDirection::Above,
            },
        }
    }
}

pub struct ExpandedContextRange {
    pub old_start: usize,
    pub new_start: usize,
    pub count: usize,
}

pub const EXPANDED_CONTEXT_STEP: usize = 10;

pub fn expanded_context_range(hunks: &[DiffHunk], hunk_idx: usize) -> Option<ExpandedContextRange> {
    let hunk = hunks.get(hunk_idx)?;
    let (old_start, new_start) = parse_hunk_header(&hunk.header)?;

    let (prev_old_end, prev_new_end) = if hunk_idx == 0 {
        (1_u64, 1_u64)
    } else {
        let prev = &hunks[hunk_idx - 1];
        let (prev_old_start, prev_new_start) = parse_hunk_header(&prev.header)?;
        let prev_old_count = prev
            .lines
            .iter()
            .filter(|line| matches!(line, DiffLine::Removed(_) | DiffLine::Context(_)))
            .count() as u64;
        let prev_new_count = prev
            .lines
            .iter()
            .filter(|line| matches!(line, DiffLine::Added(_) | DiffLine::Context(_)))
            .count() as u64;
        (
            prev_old_start.saturating_add(prev_old_count),
            prev_new_start.saturating_add(prev_new_count),
        )
    };

    let old_gap = old_start.saturating_sub(prev_old_end);
    let new_gap = new_start.saturating_sub(prev_new_end);
    if old_gap == 0 || new_gap == 0 || old_gap != new_gap {
        return None;
    }

    Some(ExpandedContextRange {
        old_start: prev_old_end as usize,
        new_start: prev_new_end as usize,
        count: old_gap as usize,
    })
}

pub fn expanded_context_window(
    hunks: &[DiffHunk],
    hunk_idx: usize,
    expanded_count: usize,
) -> Option<ExpandedContextRange> {
    if expanded_count == 0 {
        return None;
    }
    let full_range = expanded_context_range(hunks, hunk_idx)?;
    let count = full_range.count.min(expanded_count);

    Some(ExpandedContextRange {
        old_start: full_range.old_start + full_range.count - count,
        new_start: full_range.new_start + full_range.count - count,
        count,
    })
}

/// Starting `(old_line, new_line)` immediately after the final hunk.
pub fn tail_context_start(hunks: &[DiffHunk]) -> Option<(usize, usize)> {
    let last = hunks.last()?;
    let (old_start, new_start) = parse_hunk_header(&last.header)?;
    let old_count = last
        .lines
        .iter()
        .filter(|line| matches!(line, DiffLine::Removed(_) | DiffLine::Context(_)))
        .count() as u64;
    let new_count = last
        .lines
        .iter()
        .filter(|line| matches!(line, DiffLine::Added(_) | DiffLine::Context(_)))
        .count() as u64;
    let old_end = old_start.checked_add(old_count)?;
    let new_end = new_start.checked_add(new_count)?;
    Some((old_end as usize, new_end as usize))
}

/// Context window growing downward from immediately after the final hunk.
pub fn tail_context_window(
    hunks: &[DiffHunk],
    expanded_count: usize,
) -> Option<ExpandedContextRange> {
    if expanded_count == 0 {
        return None;
    }
    let (old_start, new_start) = tail_context_start(hunks)?;
    Some(ExpandedContextRange {
        old_start,
        new_start,
        count: expanded_count,
    })
}

/// Context window growing downward from immediately after `hunk_idx`.
pub fn below_context_window(
    hunks: &[DiffHunk],
    hunk_idx: usize,
    expanded_count: usize,
) -> Option<ExpandedContextRange> {
    if expanded_count == 0 || hunk_idx >= hunks.len() {
        return None;
    }
    if hunk_idx + 1 < hunks.len() {
        let full_range = expanded_context_range(hunks, hunk_idx + 1)?;
        let count = full_range.count.min(expanded_count);
        Some(ExpandedContextRange {
            old_start: full_range.old_start,
            new_start: full_range.new_start,
            count,
        })
    } else {
        tail_context_window(hunks, expanded_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DiffHunk, DiffLine};

    #[test]
    fn context_window_grows_toward_previous_hunk() {
        let hunks = [
            DiffHunk {
                header: "@@ -1,2 +1,2 @@".into(),
                lines: vec![
                    DiffLine::Context("one".into()),
                    DiffLine::Context("two".into()),
                ],
            },
            DiffHunk {
                header: "@@ -20,1 +20,1 @@".into(),
                lines: vec![DiffLine::Added("changed".into())],
            },
        ];
        let full = expanded_context_range(&hunks, 1).unwrap();
        assert_eq!((full.old_start, full.new_start, full.count), (3, 3, 17));
        let window = expanded_context_window(&hunks, 1, 10).unwrap();
        assert_eq!(
            (window.old_start, window.new_start, window.count),
            (10, 10, 10)
        );
        let partial = expanded_context_window(&hunks, 1, 7).unwrap();
        assert_eq!(
            (partial.old_start, partial.new_start, partial.count),
            (13, 13, 7)
        );
        let grown = expanded_context_window(&hunks, 1, 20).unwrap();
        assert_eq!((grown.old_start, grown.new_start, grown.count), (3, 3, 17));
        assert!(expanded_context_window(&hunks, 1, 0).is_none());
    }

    #[test]
    fn context_range_ignores_overflowing_hunk_header() {
        let hunks = [
            DiffHunk {
                header: "@@ -18446744073709551615,1 +1 @@".into(),
                lines: vec![DiffLine::Context("one".into())],
            },
            DiffHunk {
                header: "@@ -5,1 +5,1 @@".into(),
                lines: vec![DiffLine::Added("changed".into())],
            },
        ];
        assert!(expanded_context_range(&hunks, 1).is_none());
    }

    #[test]
    fn tail_context_window_grows_downward_after_last_hunk() {
        let hunks = [DiffHunk {
            header: "@@ -1,2 +1,3 @@".into(),
            lines: vec![
                DiffLine::Context("one".into()),
                DiffLine::Removed("old".into()),
                DiffLine::Added("new1".into()),
                DiffLine::Added("new2".into()),
            ],
        }];
        let first = tail_context_window(&hunks, 10).unwrap();
        assert_eq!((first.old_start, first.new_start, first.count), (3, 4, 10));
        let grown = tail_context_window(&hunks, 20).unwrap();
        assert_eq!((grown.old_start, grown.new_start, grown.count), (3, 4, 20));
        assert!(tail_context_window(&hunks, 0).is_none());
    }

    #[test]
    fn below_context_window_grows_downward_between_hunks_and_after_last() {
        let hunks = [
            DiffHunk {
                header: "@@ -1,2 +1,3 @@".into(),
                lines: vec![
                    DiffLine::Context("one".into()),
                    DiffLine::Removed("old".into()),
                    DiffLine::Added("new1".into()),
                    DiffLine::Added("new2".into()),
                ],
            },
            DiffHunk {
                header: "@@ -20,1 +21,1 @@".into(),
                lines: vec![DiffLine::Context("twenty".into())],
            },
        ];
        let first = below_context_window(&hunks, 0, 10).unwrap();
        assert_eq!((first.old_start, first.new_start, first.count), (3, 4, 10));
        let capped = below_context_window(&hunks, 0, 25).unwrap();
        assert_eq!(
            (capped.old_start, capped.new_start, capped.count),
            (3, 4, 17)
        );
        let tail = below_context_window(&hunks, 1, 10).unwrap();
        assert_eq!((tail.old_start, tail.new_start, tail.count), (21, 22, 10));
        assert!(below_context_window(&hunks, 0, 0).is_none());
        assert!(below_context_window(&hunks, 2, 10).is_none());
    }
}
