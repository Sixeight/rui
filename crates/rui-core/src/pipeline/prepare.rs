use anyhow::Result;

use super::core::Stage;
use super::model::{
    GitHubParsedFiles, GitHubPreparedDiff, LocalDiffRequest, ParsedDiffBundle, PipelineContext,
    PreparedDiffBundle,
};

pub struct LocalGeneratedFlagsStage;

impl Stage<(LocalDiffRequest, ParsedDiffBundle), PreparedDiffBundle> for LocalGeneratedFlagsStage {
    fn run(
        &self,
        input: (LocalDiffRequest, ParsedDiffBundle),
        _ctx: &PipelineContext,
    ) -> Result<PreparedDiffBundle> {
        let (request, parsed) = input;
        let mut files = parsed.files;
        let (generated_patterns, documentation_patterns) =
            if request.include_local_generated_patterns {
                let patterns = crate::local::local_linguist_patterns(&request.local_repo.root);
                (patterns.generated, patterns.documentation)
            } else {
                (request.generated_patterns, request.documentation_patterns)
            };
        let paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
        let attr_matches = crate::local::check_linguist_attrs(&request.local_repo.root, &paths);

        for file in &mut files {
            file.generated = file.generated
                || attr_matches.generated.contains(&file.path)
                || (!attr_matches.generated_disabled.contains(&file.path)
                    && crate::github::client::is_generated_by_attrs(
                        &file.path,
                        &generated_patterns,
                    ))
                || crate::github::client::is_generated_path(&file.path, &request.auto_generated);
            file.documentation = file.documentation
                || attr_matches.documentation.contains(&file.path)
                || (!attr_matches.documentation_disabled.contains(&file.path)
                    && crate::github::client::is_documentation_by_attrs(
                        &file.path,
                        &documentation_patterns,
                    ));
            file.is_test = crate::types::is_test_path(&file.path, &request.test_patterns);
        }

        Ok(PreparedDiffBundle {
            raw: parsed.raw,
            files,
            generated_patterns,
            documentation_patterns,
        })
    }
}

pub struct GitHubGeneratedFlagsStage;

impl Stage<GitHubParsedFiles, GitHubPreparedDiff> for GitHubGeneratedFlagsStage {
    fn run(&self, input: GitHubParsedFiles, _ctx: &PipelineContext) -> Result<GitHubPreparedDiff> {
        let mut files = input.files;
        for file in &mut files {
            file.generated = file.generated
                || crate::github::client::is_generated_by_attrs(
                    &file.path,
                    &input.generated_patterns,
                )
                || crate::github::client::is_generated_path(&file.path, &input.auto_generated);
            file.documentation = file.documentation
                || crate::github::client::is_documentation_by_attrs(
                    &file.path,
                    &input.documentation_patterns,
                );
            file.is_test = crate::types::is_test_path(&file.path, &input.test_patterns);
        }
        Ok(GitHubPreparedDiff {
            files,
            generated_patterns: input.generated_patterns,
            documentation_patterns: input.documentation_patterns,
        })
    }
}
