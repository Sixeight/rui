use anyhow::Result;

use super::core::Stage;
use super::model::{
    LocalDiffRequest, LocalSourceBundle, ParsedDiffBundle, PipelineContext, PreparedDiffBundle,
    RawDiff,
};
use super::parse::UnifiedDiffParser;
use super::prepare::LocalGeneratedFlagsStage;
use super::source::LocalGitDiffSource;

pub struct DefaultLocalDiffPipeline {
    source: Box<dyn Stage<LocalDiffRequest, LocalSourceBundle>>,
    parse: Box<dyn Stage<RawDiff, ParsedDiffBundle>>,
    prepare: Box<dyn Stage<(LocalDiffRequest, ParsedDiffBundle), PreparedDiffBundle>>,
    prepare_passes: Vec<Box<dyn Stage<PreparedDiffBundle, PreparedDiffBundle>>>,
}

impl Default for DefaultLocalDiffPipeline {
    fn default() -> Self {
        Self {
            source: Box::new(LocalGitDiffSource),
            parse: Box::new(UnifiedDiffParser),
            prepare: Box::new(LocalGeneratedFlagsStage),
            prepare_passes: Vec::new(),
        }
    }
}

impl DefaultLocalDiffPipeline {
    #[allow(dead_code)]
    pub fn add_prepare_pass(
        mut self,
        pass: Box<dyn Stage<PreparedDiffBundle, PreparedDiffBundle>>,
    ) -> Self {
        self.prepare_passes.push(pass);
        self
    }

    pub fn run(
        &self,
        input: LocalDiffRequest,
        ctx: &PipelineContext,
    ) -> Result<PreparedDiffBundle> {
        let source = self.source.run(input, ctx)?;
        let LocalSourceBundle { request, raw } = source;
        let parsed = self.parse.run(raw, ctx)?;
        let mut prepared = self.prepare.run((request, parsed), ctx)?;
        for pass in &self.prepare_passes {
            prepared = pass.run(prepared, ctx)?;
        }
        Ok(prepared)
    }
}

pub fn run_default_local_diff_pipeline(
    input: LocalDiffRequest,
    ctx: &PipelineContext,
) -> Result<PreparedDiffBundle> {
    crate::telemetry::observe_pipeline("local_diff", || {
        DefaultLocalDiffPipeline::default().run(input, ctx)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn git(root: &std::path::Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {:?} failed", args);
    }

    #[test]
    fn local_diff_pipeline_marks_generated_files_from_attrs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "test"]);
        git(root, &["config", "commit.gpgSign", "false"]);

        std::fs::create_dir_all(root.join("gen")).unwrap();
        std::fs::write(root.join(".gitattributes"), "gen/** linguist-generated\n").unwrap();
        std::fs::write(root.join("gen/file.rs"), "fn old() {}\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "base"]);

        std::fs::write(root.join("gen/file.rs"), "fn new() {}\n").unwrap();

        let request = LocalDiffRequest {
            local_repo: crate::local::LocalRepo {
                root: root.to_path_buf(),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            },
            base_sha: "HEAD".to_string(),
            head_sha: None,
            context_lines: 3,
            auto_generated: Vec::new(),
            test_patterns: Vec::new(),
            generated_patterns: Vec::new(),
            documentation_patterns: Vec::new(),
            include_local_generated_patterns: false,
            log: None,
        };

        let prepared =
            run_default_local_diff_pipeline(request, &PipelineContext::default()).unwrap();
        assert_eq!(prepared.files.len(), 1);
        assert!(prepared.files[0].generated);
        assert!(prepared.raw.text.contains("diff --git"));
    }

    #[test]
    fn local_diff_pipeline_marks_gitattributes_documentation_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "test"]);
        git(root, &["config", "commit.gpgSign", "false"]);

        std::fs::create_dir_all(root.join("api")).unwrap();
        std::fs::write(
            root.join(".gitattributes"),
            "api/** linguist-documentation\n",
        )
        .unwrap();
        std::fs::write(root.join("api/reference.go"), "package reference\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "base"]);

        std::fs::write(
            root.join("api/reference.go"),
            "package reference\n\nvar _ = 1\n",
        )
        .unwrap();

        let request = LocalDiffRequest {
            local_repo: crate::local::LocalRepo {
                root: root.to_path_buf(),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            },
            base_sha: "HEAD".to_string(),
            head_sha: None,
            context_lines: 3,
            auto_generated: Vec::new(),
            test_patterns: Vec::new(),
            generated_patterns: Vec::new(),
            documentation_patterns: Vec::new(),
            include_local_generated_patterns: false,
            log: None,
        };

        let prepared =
            run_default_local_diff_pipeline(request, &PipelineContext::default()).unwrap();
        assert_eq!(prepared.files.len(), 1);
        assert!(prepared.files[0].documentation);
        assert!(!prepared.files[0].generated);
    }

    #[test]
    fn local_diff_pipeline_applies_custom_test_patterns() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "test"]);
        git(root, &["config", "commit.gpgSign", "false"]);

        std::fs::create_dir_all(root.join("qa")).unwrap();
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::write(root.join("qa/smoke.rs"), "fn a() {}\n").unwrap();
        std::fs::write(root.join("tests/helper.rs"), "fn b() {}\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "base"]);

        std::fs::write(root.join("qa/smoke.rs"), "fn a() { 1; }\n").unwrap();
        std::fs::write(root.join("tests/helper.rs"), "fn b() { 2; }\n").unwrap();

        let request = LocalDiffRequest {
            local_repo: crate::local::LocalRepo {
                root: root.to_path_buf(),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            },
            base_sha: "HEAD".to_string(),
            head_sha: None,
            context_lines: 3,
            auto_generated: Vec::new(),
            test_patterns: vec!["qa/**".to_string(), "!tests/helper.rs".to_string()],
            generated_patterns: Vec::new(),
            documentation_patterns: Vec::new(),
            include_local_generated_patterns: false,
            log: None,
        };

        let prepared =
            run_default_local_diff_pipeline(request, &PipelineContext::default()).unwrap();
        let smoke = prepared
            .files
            .iter()
            .find(|f| f.path == "qa/smoke.rs")
            .unwrap();
        let helper = prepared
            .files
            .iter()
            .find(|f| f.path == "tests/helper.rs")
            .unwrap();
        assert!(smoke.is_test);
        assert!(!helper.is_test);
    }

    struct CapturingLocalSource(Arc<AtomicUsize>);

    impl Stage<LocalDiffRequest, LocalSourceBundle> for CapturingLocalSource {
        fn run(
            &self,
            input: LocalDiffRequest,
            _ctx: &PipelineContext,
        ) -> Result<LocalSourceBundle> {
            let text = "diff --git a/gen/file.rs b/gen/file.rs\nindex 1111111..2222222 100644\n--- a/gen/file.rs\n+++ b/gen/file.rs\n@@ -1 +1 @@\n-fn old() {}\n+fn new() {}\n".to_string();
            self.0.store(text.as_ptr() as usize, Ordering::Relaxed);
            Ok(LocalSourceBundle {
                request: input,
                raw: super::super::model::RawDiff {
                    source: super::super::model::DiffSourceKind::LocalGit,
                    text,
                },
            })
        }
    }

    #[test]
    fn local_diff_pipeline_transfers_raw_diff_without_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        std::fs::write(root.join(".gitattributes"), "gen/** linguist-generated\n").unwrap();

        let source_raw_ptr = Arc::new(AtomicUsize::new(0));
        let generated_patterns = vec![("generated/**".to_string(), true)];
        let generated_patterns_ptr = generated_patterns.as_ptr() as usize;
        let documentation_patterns = vec![("docs/**".to_string(), false)];
        let documentation_patterns_ptr = documentation_patterns.as_ptr() as usize;
        let request = LocalDiffRequest {
            local_repo: crate::local::LocalRepo {
                root: root.to_path_buf(),
                owner: "owner".to_string(),
                repo: "repo".to_string(),
            },
            base_sha: "HEAD".to_string(),
            head_sha: None,
            context_lines: 3,
            auto_generated: Vec::new(),
            test_patterns: Vec::new(),
            generated_patterns,
            documentation_patterns,
            include_local_generated_patterns: false,
            log: None,
        };
        let pipeline = DefaultLocalDiffPipeline {
            source: Box::new(CapturingLocalSource(Arc::clone(&source_raw_ptr))),
            parse: Box::new(UnifiedDiffParser),
            prepare: Box::new(LocalGeneratedFlagsStage),
            prepare_passes: Vec::new(),
        };

        let prepared = pipeline.run(request, &PipelineContext::default()).unwrap();

        assert_eq!(
            prepared.raw.text.as_ptr() as usize,
            source_raw_ptr.load(Ordering::Relaxed),
            "raw diff text should keep its allocation through the pipeline"
        );
        assert_eq!(
            prepared.generated_patterns.as_ptr() as usize,
            generated_patterns_ptr
        );
        assert_eq!(
            prepared.documentation_patterns.as_ptr() as usize,
            documentation_patterns_ptr
        );
        assert_eq!(prepared.files.len(), 1);
        assert_eq!(prepared.files[0].path, "gen/file.rs");
        assert!(prepared.files[0].generated);
    }
}
