use anyhow::Result;

use super::core::Stage;
use super::model::{
    GitHubFetchedFiles, GitHubParsedFiles, ParsedDiffBundle, PipelineContext, RawDiff,
};

pub struct UnifiedDiffParser;

impl Stage<RawDiff, ParsedDiffBundle> for UnifiedDiffParser {
    fn run(&self, input: RawDiff, _ctx: &PipelineContext) -> Result<ParsedDiffBundle> {
        let files = crate::types::parse_git_diff(&input.text);
        Ok(ParsedDiffBundle { raw: input, files })
    }
}

pub struct GitHubFilesParser;

impl Stage<GitHubFetchedFiles, GitHubParsedFiles> for GitHubFilesParser {
    fn run(&self, input: GitHubFetchedFiles, _ctx: &PipelineContext) -> Result<GitHubParsedFiles> {
        Ok(GitHubParsedFiles {
            files: input.files,
            generated_patterns: input.generated_patterns,
            documentation_patterns: input.documentation_patterns,
            auto_generated: input.auto_generated,
            test_patterns: input.test_patterns,
        })
    }
}
