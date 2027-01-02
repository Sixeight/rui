use serde::{Deserialize, Serialize};

fn is_false(v: &bool) -> bool {
    !*v
}

/// Compact styled text fragment mapped directly to `rex.tui.style{ ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyledSpan {
    pub t: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub b: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub i: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub d: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub u: bool,
}

impl StyledSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            t: text.into(),
            fg: None,
            bg: None,
            b: false,
            i: false,
            d: false,
            u: false,
        }
    }

    pub fn fg(text: impl Into<String>, color: &str) -> Self {
        Self {
            fg: Some(color.to_string()),
            ..Self::plain(text)
        }
    }

    pub fn same_style(&self, other: &Self) -> bool {
        self.fg == other.fg
            && self.bg == other.bg
            && self.b == other.b
            && self.i == other.i
            && self.d == other.d
            && self.u == other.u
    }
}

pub type StyledLine = Vec<StyledSpan>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfoResponse {
    pub root: String,
    pub owner: String,
    pub repo: String,
    pub has_github_remote: bool,
    pub branch: String,
    pub default_base: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoSummary {
    pub owner: String,
    pub repo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDiffHeader {
    pub number: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    pub head_sha: String,
    pub base_sha: String,
    pub head_ref: String,
    pub base_ref: String,
    pub state: String,
    pub draft: bool,
    pub author: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_lines: Vec<StyledLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffDocumentResponse {
    /// `"local"` or `"pr"`.
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<RepoSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<PrDiffHeader>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_mode: Option<String>,
    pub ignore_whitespace: bool,
    pub total_added: usize,
    pub total_removed: usize,
    pub substitutions_count: usize,
    pub moved_count: usize,
    pub files: Vec<BlockDiffFile>,
    pub pr_comments: Vec<BlockPrComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockDiffFile {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_path: Option<String>,
    pub status: String,
    pub added: usize,
    pub removed: usize,
    pub viewed: bool,
    pub generated: bool,
    pub documentation: bool,
    pub is_test: bool,
    pub truncated: bool,
    pub comment_count: usize,
    pub unresolved_comment_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockfile_summary: Option<Vec<String>>,
    #[serde(default)]
    pub is_markdown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markdown_source: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markdown_lines: Vec<StyledLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paired_blocks: Vec<BlockPairedBlock>,
    pub file_threads: Vec<BlockCommentThread>,
    pub lines: Vec<BlockDiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockPairedBlock {
    pub start: usize,
    pub removed_count: usize,
    pub added_count: usize,
    pub rows: Vec<(Option<usize>, Option<usize>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockDiffLine {
    pub diff_idx: usize,
    /// `"hunk"`, `"context"`, `"added"`, `"removed"`, or `"header"`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_line: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_line: Option<u64>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<StyledSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub breadcrumb: Option<String>,
    pub is_moved: bool,
    pub is_substitution: bool,
    pub is_indent_only: bool,
    pub is_adaptive_hidden: bool,
    pub importance: String,
    pub threads: Vec<BlockCommentThread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockCommentThread {
    pub node_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub side: String,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<BlockReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockReviewComment {
    pub id: u64,
    pub author: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_lines: Vec<StyledLine>,
    pub created_at: String,
    pub is_minimized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockPrComment {
    pub author: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_lines: Vec<StyledLine>,
    pub created_at: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrListResponse {
    pub owner: String,
    pub repo: String,
    pub scope: String,
    pub prs: Vec<BlockPrSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockPrSummary {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub draft: bool,
    pub checks_state: String,
    pub review_state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_decision: Option<String>,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub comment_count: u64,
    pub unresolved_threads: u64,
    pub head_ref: String,
    pub base_ref: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionResponse {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallResponse {
    pub config_dir: String,
    pub init_lua_path: String,
    pub block_lua_path: String,
    pub wired_config_init: bool,
    pub root_init_lua_path: String,
    pub next_steps: Vec<String>,
}
