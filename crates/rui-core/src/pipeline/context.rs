use crate::types::{DiffHunk, DiffLine, parse_hunk_header};

pub struct ExpandedContextRange {
    pub old_start: usize,
    pub new_start: usize,
    pub count: usize,
}

const EXPANDED_CONTEXT_STEP: usize = 10;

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
    let full_range = expanded_context_range(hunks, hunk_idx)?;
    let count = full_range
        .count
        .min(expanded_count.max(EXPANDED_CONTEXT_STEP));

    Some(ExpandedContextRange {
        old_start: full_range.old_start + full_range.count - count,
        new_start: full_range.new_start + full_range.count - count,
        count,
    })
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
        let grown = expanded_context_window(&hunks, 1, 20).unwrap();
        assert_eq!((grown.old_start, grown.new_start, grown.count), (3, 3, 17));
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
}
