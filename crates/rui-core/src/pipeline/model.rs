use std::path::PathBuf;
use std::sync::Arc;

use crate::local::LocalRepo;
use crate::moved::MovedCodeMap;
use crate::pipeline::ci::CiAnnotationMap;
use crate::pipeline::types::AnnotatedDiff;
use crate::types::{CommentThread, DiffFile, DiffHunk, PendingReviewComment};

#[derive(Clone, Default)]
pub struct PipelineContext {
    source_analyzer: Option<Arc<dyn crate::source::SourceAnalyzer>>,
}

impl PipelineContext {
    pub fn with_source_analyzer(analyzer: Arc<dyn crate::source::SourceAnalyzer>) -> Self {
        Self {
            source_analyzer: Some(analyzer),
        }
    }

    pub fn source_analyzer(&self) -> Option<&dyn crate::source::SourceAnalyzer> {
        self.source_analyzer.as_deref()
    }
}

impl std::fmt::Debug for PipelineContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipelineContext")
            .field("source_analyzer", &self.source_analyzer.is_some())
            .finish()
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSourceKind {
    LocalGit,
    GitHubPrFiles,
    GitHubRawPatch,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct RawDiff {
    pub source: DiffSourceKind,
    pub text: String,
}

pub type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
pub struct LocalDiffRequest {
    pub local_repo: LocalRepo,
    pub base_sha: String,
    pub head_sha: Option<String>,
    pub context_lines: usize,
    pub auto_generated: Vec<String>,
    pub test_patterns: Vec<String>,
    pub generated_patterns: Vec<(String, bool)>,
    pub documentation_patterns: Vec<(String, bool)>,
    pub include_local_generated_patterns: bool,
    pub log: Option<LogFn>,
}

#[derive(Clone)]
pub struct LocalSourceBundle {
    pub request: LocalDiffRequest,
    pub raw: RawDiff,
}

#[derive(Debug, Clone)]
pub struct ParsedDiffBundle {
    pub raw: RawDiff,
    pub files: Vec<DiffFile>,
}

#[derive(Debug, Clone)]
pub struct PreparedDiffBundle {
    pub raw: RawDiff,
    pub files: Vec<DiffFile>,
    pub generated_patterns: Vec<(String, bool)>,
    pub documentation_patterns: Vec<(String, bool)>,
}

#[derive(Debug, Clone)]
pub struct GitHubPrFilesRequest {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub auto_generated: Vec<String>,
    pub test_patterns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GitHubCompareRequest {
    pub owner: String,
    pub repo: String,
    pub base: String,
    pub head: String,
    pub generated_patterns: Vec<(String, bool)>,
    pub documentation_patterns: Vec<(String, bool)>,
    pub auto_generated: Vec<String>,
    pub test_patterns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GitHubFetchedFiles {
    pub files: Vec<DiffFile>,
    pub generated_patterns: Vec<(String, bool)>,
    pub documentation_patterns: Vec<(String, bool)>,
    pub auto_generated: Vec<String>,
    pub test_patterns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GitHubParsedFiles {
    pub files: Vec<DiffFile>,
    pub generated_patterns: Vec<(String, bool)>,
    pub documentation_patterns: Vec<(String, bool)>,
    pub auto_generated: Vec<String>,
    pub test_patterns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GitHubPreparedDiff {
    pub files: Vec<DiffFile>,
    pub generated_patterns: Vec<(String, bool)>,
    pub documentation_patterns: Vec<(String, bool)>,
}

#[derive(Debug, Clone)]
pub struct AnnotationRequest {
    pub hunks: Vec<DiffHunk>,
    pub moved_code: MovedCodeMap,
    pub pr_substitutions: crate::pipeline::substitution::PrSubstitutions,
    pub file_index: usize,
    pub threads: Vec<CommentThread>,
    pub pending: Vec<PendingReviewComment>,
    pub file_path: String,
    pub is_test_file: bool,
    pub hide_resolved: bool,
    pub ci_map: CiAnnotationMap,
    pub adaptive_context: bool,
    pub worktree_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct PreparedAnnotation {
    pub hunks: Vec<DiffHunk>,
    pub moved_code: MovedCodeMap,
    pub pr_substitutions: crate::pipeline::substitution::PrSubstitutions,
    pub file_index: usize,
    pub threads: Vec<CommentThread>,
    pub pending: Vec<PendingReviewComment>,
    pub file_path: String,
    pub is_test_file: bool,
    pub hide_resolved: bool,
    pub ci_map: CiAnnotationMap,
    pub adaptive_context: bool,
    pub worktree_path: Option<PathBuf>,
}

impl From<AnnotationRequest> for PreparedAnnotation {
    fn from(value: AnnotationRequest) -> Self {
        Self {
            hunks: value.hunks,
            moved_code: value.moved_code,
            pr_substitutions: value.pr_substitutions,
            file_index: value.file_index,
            threads: value.threads,
            pending: value.pending,
            file_path: value.file_path,
            is_test_file: value.is_test_file,
            hide_resolved: value.hide_resolved,
            ci_map: value.ci_map,
            adaptive_context: value.adaptive_context,
            worktree_path: value.worktree_path,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnnotatedDiffBundle {
    pub prepared: PreparedAnnotation,
    pub annotated: AnnotatedDiff,
    pub breadcrumbs: Vec<Option<String>>,
}
