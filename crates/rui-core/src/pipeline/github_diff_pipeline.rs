use anyhow::Result;

use super::core::Stage;
use super::model::{
    GitHubCompareRequest, GitHubFetchedFiles, GitHubParsedFiles, GitHubPrFilesRequest,
    GitHubPreparedDiff, PipelineContext,
};
use super::parse::GitHubFilesParser;
use super::prepare::GitHubGeneratedFlagsStage;
use super::source::{GitHubCompareSource, GitHubPrFilesSource};

pub struct DefaultGitHubPrDiffPipeline {
    source: Box<dyn Stage<GitHubPrFilesRequest, GitHubFetchedFiles>>,
    parse: Box<dyn Stage<GitHubFetchedFiles, GitHubParsedFiles>>,
    prepare: Vec<Box<dyn Stage<GitHubPreparedDiff, GitHubPreparedDiff>>>,
}

pub struct DefaultGitHubCompareDiffPipeline {
    source: Box<dyn Stage<GitHubCompareRequest, GitHubFetchedFiles>>,
    parse: Box<dyn Stage<GitHubFetchedFiles, GitHubParsedFiles>>,
    prepare: Vec<Box<dyn Stage<GitHubPreparedDiff, GitHubPreparedDiff>>>,
}

struct InitialGitHubPrepareStage;

impl Stage<GitHubParsedFiles, GitHubPreparedDiff> for InitialGitHubPrepareStage {
    fn run(&self, input: GitHubParsedFiles, ctx: &PipelineContext) -> Result<GitHubPreparedDiff> {
        GitHubGeneratedFlagsStage.run(input, ctx)
    }
}

impl Default for DefaultGitHubPrDiffPipeline {
    fn default() -> Self {
        Self {
            source: Box::new(GitHubPrFilesSource),
            parse: Box::new(GitHubFilesParser),
            prepare: Vec::new(),
        }
    }
}

impl Default for DefaultGitHubCompareDiffPipeline {
    fn default() -> Self {
        Self {
            source: Box::new(GitHubCompareSource),
            parse: Box::new(GitHubFilesParser),
            prepare: Vec::new(),
        }
    }
}

fn run_prepare_passes(
    mut prepared: GitHubPreparedDiff,
    prepare: &[Box<dyn Stage<GitHubPreparedDiff, GitHubPreparedDiff>>],
    ctx: &PipelineContext,
) -> Result<GitHubPreparedDiff> {
    for pass in prepare {
        prepared = pass.run(prepared, ctx)?;
    }
    Ok(prepared)
}

impl DefaultGitHubPrDiffPipeline {
    #[allow(dead_code)]
    pub fn add_prepare_pass(
        mut self,
        pass: Box<dyn Stage<GitHubPreparedDiff, GitHubPreparedDiff>>,
    ) -> Self {
        self.prepare.push(pass);
        self
    }

    pub fn run(
        &self,
        input: GitHubPrFilesRequest,
        ctx: &PipelineContext,
    ) -> Result<GitHubPreparedDiff> {
        let fetched = self.source.run(input, ctx)?;
        let parsed = self.parse.run(fetched, ctx)?;
        let prepared = InitialGitHubPrepareStage.run(parsed, ctx)?;
        run_prepare_passes(prepared, &self.prepare, ctx)
    }
}

impl DefaultGitHubCompareDiffPipeline {
    #[allow(dead_code)]
    pub fn add_prepare_pass(
        mut self,
        pass: Box<dyn Stage<GitHubPreparedDiff, GitHubPreparedDiff>>,
    ) -> Self {
        self.prepare.push(pass);
        self
    }

    pub fn run(
        &self,
        input: GitHubCompareRequest,
        ctx: &PipelineContext,
    ) -> Result<GitHubPreparedDiff> {
        let fetched = self.source.run(input, ctx)?;
        let parsed = self.parse.run(fetched, ctx)?;
        let prepared = InitialGitHubPrepareStage.run(parsed, ctx)?;
        run_prepare_passes(prepared, &self.prepare, ctx)
    }
}

pub fn run_default_github_pr_diff_pipeline(
    input: GitHubPrFilesRequest,
    ctx: &PipelineContext,
) -> Result<GitHubPreparedDiff> {
    crate::telemetry::observe_pipeline("github_pr_diff", || {
        DefaultGitHubPrDiffPipeline::default().run(input, ctx)
    })
}

pub fn run_default_github_compare_diff_pipeline(
    input: GitHubCompareRequest,
    ctx: &PipelineContext,
) -> Result<GitHubPreparedDiff> {
    crate::telemetry::observe_pipeline("github_compare_diff", || {
        DefaultGitHubCompareDiffPipeline::default().run(input, ctx)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_prepare_marks_generated_files() {
        let parsed = GitHubParsedFiles {
            files: vec![crate::types::DiffFile::from_patch(
                "gen/output.rs",
                "@@ -1 +1 @@\n-old\n+new\n",
                "modified",
            )],
            generated_patterns: vec![("gen/**".to_string(), true)],
            documentation_patterns: Vec::new(),
            auto_generated: Vec::new(),
            test_patterns: Vec::new(),
        };

        let prepared = InitialGitHubPrepareStage
            .run(parsed, &PipelineContext::default())
            .unwrap();
        assert!(prepared.files[0].generated);
    }

    #[test]
    fn github_prepare_marks_gitattributes_documentation_files() {
        let parsed = GitHubParsedFiles {
            files: vec![crate::types::DiffFile::from_patch(
                "api/reference.go",
                "@@ -1 +1 @@\n-old\n+new\n",
                "modified",
            )],
            generated_patterns: Vec::new(),
            documentation_patterns: vec![("api/**".to_string(), true)],
            auto_generated: Vec::new(),
            test_patterns: Vec::new(),
        };

        let prepared = InitialGitHubPrepareStage
            .run(parsed, &PipelineContext::default())
            .unwrap();
        assert!(prepared.files[0].documentation);
        assert_eq!(
            crate::types::ReviewFileCategory::from_file(&prepared.files[0]),
            crate::types::ReviewFileCategory::Other
        );
    }

    #[test]
    fn github_prepare_applies_custom_test_patterns() {
        let parsed = GitHubParsedFiles {
            files: vec![
                crate::types::DiffFile::from_patch(
                    "qa/smoke.rs",
                    "@@ -1 +1 @@\n-old\n+new\n",
                    "modified",
                ),
                crate::types::DiffFile::from_patch(
                    "tests/helper.rs",
                    "@@ -1 +1 @@\n-old\n+new\n",
                    "modified",
                ),
            ],
            generated_patterns: Vec::new(),
            documentation_patterns: Vec::new(),
            auto_generated: Vec::new(),
            test_patterns: vec!["qa/**".to_string(), "!tests/helper.rs".to_string()],
        };

        let prepared = InitialGitHubPrepareStage
            .run(parsed, &PipelineContext::default())
            .unwrap();
        assert!(prepared.files[0].is_test);
        assert_eq!(
            crate::types::ReviewFileCategory::from_file(&prepared.files[0]),
            crate::types::ReviewFileCategory::Tests
        );
        assert!(!prepared.files[1].is_test);
        assert_eq!(
            crate::types::ReviewFileCategory::from_file(&prepared.files[1]),
            crate::types::ReviewFileCategory::Implementation
        );
    }
}
