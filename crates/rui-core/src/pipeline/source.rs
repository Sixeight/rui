use anyhow::Result;

use super::core::Stage;
use super::model::{
    DiffSourceKind, GitHubCompareRequest, GitHubFetchedFiles, GitHubPrFilesRequest,
    LocalDiffRequest, LocalSourceBundle, PipelineContext, RawDiff,
};

pub struct LocalGitDiffSource;

impl Stage<LocalDiffRequest, LocalSourceBundle> for LocalGitDiffSource {
    fn run(&self, input: LocalDiffRequest, _ctx: &PipelineContext) -> Result<LocalSourceBundle> {
        let log = input.log.clone();
        let text = crate::local::local_diff(
            &input.local_repo,
            &input.base_sha,
            input.head_sha.as_deref(),
            input.context_lines,
            &|msg| {
                if let Some(log) = &log {
                    log(msg);
                }
            },
        )?;
        Ok(LocalSourceBundle {
            request: input,
            raw: RawDiff {
                source: DiffSourceKind::LocalGit,
                text,
            },
        })
    }
}

pub struct GitHubPrFilesSource;

impl Stage<GitHubPrFilesRequest, GitHubFetchedFiles> for GitHubPrFilesSource {
    fn run(
        &self,
        input: GitHubPrFilesRequest,
        _ctx: &PipelineContext,
    ) -> Result<GitHubFetchedFiles> {
        let owner = input.owner.clone();
        let repo = input.repo.clone();
        let number = input.number;
        let (files, linguist_patterns) = std::thread::scope(|s| {
            let h_files = s.spawn(crate::telemetry::with_current_context(
                "fetch_diff_files",
                || crate::github::client::fetch_diff_files(&owner, &repo, number),
            ));
            let h_patterns = s.spawn(crate::telemetry::with_current_context(
                "fetch_linguist_patterns",
                || crate::github::client::fetch_linguist_patterns(&owner, &repo),
            ));
            let files = h_files
                .join()
                .map_err(|_| anyhow::anyhow!("diff files worker panicked"))?;
            let patterns = h_patterns
                .join()
                .map_err(|_| anyhow::anyhow!("generated patterns worker panicked"))?;
            Ok::<_, anyhow::Error>((files?, patterns))
        })?;
        Ok(GitHubFetchedFiles {
            files,
            generated_patterns: linguist_patterns.generated,
            documentation_patterns: linguist_patterns.documentation,
            auto_generated: input.auto_generated,
            test_patterns: input.test_patterns,
        })
    }
}

pub struct GitHubCompareSource;

impl Stage<GitHubCompareRequest, GitHubFetchedFiles> for GitHubCompareSource {
    fn run(
        &self,
        input: GitHubCompareRequest,
        _ctx: &PipelineContext,
    ) -> Result<GitHubFetchedFiles> {
        let files = crate::github::client::fetch_compare_files(
            &input.owner,
            &input.repo,
            &input.base,
            &input.head,
        )?;
        Ok(GitHubFetchedFiles {
            files,
            generated_patterns: input.generated_patterns,
            documentation_patterns: input.documentation_patterns,
            auto_generated: input.auto_generated,
            test_patterns: input.test_patterns,
        })
    }
}
