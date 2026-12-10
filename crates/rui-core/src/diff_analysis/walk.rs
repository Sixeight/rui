use super::diff::{DiffHunk, DiffLine};
use super::parse::parse_hunk_header;

pub struct DiffWalkItem<'a> {
    pub diff_idx: usize,
    pub hunk_idx: usize,
    pub old_line: u64,
    pub new_line: u64,
    pub kind: DiffWalkKind<'a>,
}

pub enum DiffWalkKind<'a> {
    HunkHeader,
    Line(&'a DiffLine),
}

pub fn walk_diff(hunks: &[DiffHunk]) -> DiffWalker<'_> {
    DiffWalker {
        hunks,
        hunk_idx: 0,
        line_idx: 0,
        diff_idx: 0,
        old_line: 0,
        new_line: 0,
        header_emitted: false,
    }
}

pub struct DiffWalker<'a> {
    hunks: &'a [DiffHunk],
    hunk_idx: usize,
    line_idx: usize,
    diff_idx: usize,
    old_line: u64,
    new_line: u64,
    header_emitted: bool,
}

impl<'a> Iterator for DiffWalker<'a> {
    type Item = DiffWalkItem<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let hunk = self.hunks.get(self.hunk_idx)?;

            if !self.header_emitted {
                self.header_emitted = true;
                let (old, new) = parse_hunk_header(&hunk.header).unwrap_or((1, 1));
                self.old_line = old;
                self.new_line = new;

                if !hunk.header.is_empty() {
                    let item = DiffWalkItem {
                        diff_idx: self.diff_idx,
                        hunk_idx: self.hunk_idx,
                        old_line: 0,
                        new_line: 0,
                        kind: DiffWalkKind::HunkHeader,
                    };
                    self.diff_idx += 1;
                    return Some(item);
                }
            }

            if self.line_idx < hunk.lines.len() {
                let dl = &hunk.lines[self.line_idx];
                let item = DiffWalkItem {
                    diff_idx: self.diff_idx,
                    hunk_idx: self.hunk_idx,
                    old_line: self.old_line,
                    new_line: self.new_line,
                    kind: DiffWalkKind::Line(dl),
                };
                match dl {
                    DiffLine::Context(_) => {
                        self.old_line += 1;
                        self.new_line += 1;
                    }
                    DiffLine::Added(_) => {
                        self.new_line += 1;
                    }
                    DiffLine::Removed(_) => {
                        self.old_line += 1;
                    }
                    DiffLine::Header(_) => {}
                }
                self.diff_idx += 1;
                self.line_idx += 1;
                return Some(item);
            }

            self.hunk_idx += 1;
            self.line_idx = 0;
            self.header_emitted = false;
        }
    }
}
