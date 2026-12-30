use std::{collections::HashMap, sync::Arc};

use crate::types::{CommentTarget, ContextExpandTarget, ReactionTarget};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MovedJumpTarget {
    pub(crate) file_index: usize,
    pub(crate) diff_idx: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FoldPreviewTarget {
    Density { file_index: usize, start: usize },
    Indent { file_index: usize, start: usize },
    Adaptive { file_index: usize, start: usize },
}

#[derive(Clone, Default)]
pub(crate) struct DiffCursorMaps {
    pub(crate) indent_fold: Arc<HashMap<usize, (usize, usize)>>,
    pub(crate) density_fold: Arc<HashMap<usize, (usize, usize)>>,
    pub(crate) adaptive_fold: Arc<HashMap<usize, (usize, usize)>>,
    pub(crate) fold_preview: Arc<HashMap<usize, FoldPreviewTarget>>,
    pub(crate) fold_anchor: Arc<HashMap<usize, (usize, usize)>>,
    pub(crate) hunk_header: Arc<HashMap<usize, usize>>,
    pub(crate) context_expand: Arc<HashMap<usize, ContextExpandTarget>>,
    pub(crate) expanded_context: Arc<HashMap<usize, ContextExpandTarget>>,
    pub(crate) comments: Arc<Vec<CommentTarget>>,
    pub(crate) left_comments: Arc<Vec<CommentTarget>>,
    pub(crate) reactions: Arc<Vec<Option<ReactionTarget>>>,
    pub(crate) moved: Arc<Vec<Option<MovedJumpTarget>>>,
    pub(crate) diff_lines: Arc<HashMap<usize, usize>>,
    pub(crate) cluster_rows: Arc<Vec<usize>>,
}
