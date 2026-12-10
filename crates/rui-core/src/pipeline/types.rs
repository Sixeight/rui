use std::collections::HashMap;

use crate::types::DiffLine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotatedLineKind {
    HunkHeader,
    Context,
    Added,
    Removed,
    Header,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LineImportance {
    Trivial,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone)]
pub struct AnnotatedLine {
    pub diff_idx: usize,
    pub old_line: Option<u64>,
    pub new_line: Option<u64>,
    pub kind: AnnotatedLineKind,
    pub content: String,
    pub paired_content: Option<String>,
    pub is_moved: bool,
    pub ci_annotations: Vec<crate::pipeline::ci::CiAnnotation>,
    pub importance: LineImportance,
    pub is_indent_only: bool,
    pub is_adaptive_hidden: bool,
    pub is_reformat_significant: bool,
    /// The change only applies a PR-wide rename.
    pub is_substitution: bool,
}

impl AnnotatedLine {
    pub fn to_diff_line(&self) -> DiffLine {
        match self.kind {
            AnnotatedLineKind::Context => DiffLine::Context(self.content.clone()),
            AnnotatedLineKind::Added => DiffLine::Added(self.content.clone()),
            AnnotatedLineKind::Removed => DiffLine::Removed(self.content.clone()),
            AnnotatedLineKind::Header | AnnotatedLineKind::HunkHeader => {
                DiffLine::Header(self.content.clone())
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PairedBlock {
    pub start: usize,
    pub removed_count: usize,
    pub added_count: usize,
}

#[derive(Debug, Clone)]
pub struct AnnotatedDiff {
    pub lines: Vec<AnnotatedLine>,
    pub paired_blocks: Vec<PairedBlock>,
    pub comment_map: HashMap<usize, Vec<usize>>,
    pub pending_map: HashMap<usize, Vec<usize>>,
    pub substitutions: Vec<crate::pipeline::substitution::SubstitutionDetection>,
}
