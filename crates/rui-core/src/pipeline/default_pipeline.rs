use anyhow::Result;
use std::path::Path;

use super::ci::CiAnnotationMap;
use super::types::AnnotatedDiff;
use crate::moved::MovedCodeMap;
use crate::pipeline::substitution::PrSubstitutions;
use crate::types::{CommentThread, DiffHunk, PendingReviewComment};

use super::annotate::{annotate_diff_with_test_flag, apply_adaptive_context};
use super::breadcrumb::compute_file_breadcrumbs;
use super::core::{Stage, run_stage_sequence};
use super::model::{AnnotatedDiffBundle, AnnotationRequest, PipelineContext, PreparedAnnotation};

pub struct DefaultAnnotationPipeline {
    prepare: Vec<Box<dyn Stage<PreparedAnnotation, PreparedAnnotation>>>,
    annotate: Box<dyn Stage<PreparedAnnotation, AnnotatedDiffBundle>>,
    analyze: Vec<Box<dyn Stage<AnnotatedDiffBundle, AnnotatedDiffBundle>>>,
}

impl Default for DefaultAnnotationPipeline {
    fn default() -> Self {
        Self {
            prepare: Vec::new(),
            annotate: Box::new(AnnotateStage),
            analyze: vec![Box::new(AdaptiveContextStage), Box::new(BreadcrumbStage)],
        }
    }
}

impl DefaultAnnotationPipeline {
    #[allow(dead_code)]
    pub fn add_prepare_pass(
        mut self,
        pass: Box<dyn Stage<PreparedAnnotation, PreparedAnnotation>>,
    ) -> Self {
        self.prepare.push(pass);
        self
    }

    #[allow(dead_code)]
    pub fn add_analyze_pass(
        mut self,
        pass: Box<dyn Stage<AnnotatedDiffBundle, AnnotatedDiffBundle>>,
    ) -> Self {
        self.analyze.push(pass);
        self
    }

    pub fn run(
        &self,
        input: AnnotationRequest,
        ctx: &PipelineContext,
    ) -> Result<AnnotatedDiffBundle> {
        let prepared = run_stage_sequence(PreparedAnnotation::from(input), &self.prepare, ctx)?;
        let bundle = self.annotate.run(prepared, ctx)?;
        run_stage_sequence(bundle, &self.analyze, ctx)
    }
}

pub fn run_default_annotation_pipeline(
    input: AnnotationRequest,
    ctx: &PipelineContext,
) -> Result<AnnotatedDiffBundle> {
    crate::telemetry::observe_pipeline("annotation", || {
        DefaultAnnotationPipeline::default().run(input, ctx)
    })
}

/// Borrowed inputs for synchronous annotation without cloning request data.
#[derive(Clone, Copy)]
pub struct AnnotationInput<'a> {
    pub hunks: &'a [DiffHunk],
    pub moved_code: &'a MovedCodeMap,
    pub pr_substitutions: &'a PrSubstitutions,
    pub file_index: usize,
    pub threads: &'a [CommentThread],
    pub pending: &'a [PendingReviewComment],
    pub file_path: &'a str,
    pub is_test_file: bool,
    pub hide_resolved: bool,
    pub ci_map: &'a CiAnnotationMap,
    pub adaptive_context: bool,
    pub worktree_path: Option<&'a Path>,
}

impl<'a> From<&'a PreparedAnnotation> for AnnotationInput<'a> {
    fn from(value: &'a PreparedAnnotation) -> Self {
        Self {
            hunks: &value.hunks,
            moved_code: &value.moved_code,
            pr_substitutions: &value.pr_substitutions,
            file_index: value.file_index,
            threads: &value.threads,
            pending: &value.pending,
            file_path: &value.file_path,
            is_test_file: value.is_test_file,
            hide_resolved: value.hide_resolved,
            ci_map: &value.ci_map,
            adaptive_context: value.adaptive_context,
            worktree_path: value.worktree_path.as_deref(),
        }
    }
}

pub fn run_default_annotation_pipeline_borrowed(
    input: AnnotationInput<'_>,
    ctx: &PipelineContext,
) -> Result<(AnnotatedDiff, Vec<Option<String>>)> {
    crate::telemetry::observe_pipeline("annotation", || {
        let mut annotated = annotate_input(&input);
        if input.adaptive_context {
            apply_adaptive_context(&mut annotated);
        }
        let breadcrumbs = input_breadcrumbs(&input, ctx);
        Ok((annotated, breadcrumbs))
    })
}

fn annotate_input(input: &AnnotationInput<'_>) -> AnnotatedDiff {
    let mut annotated = annotate_diff_with_test_flag(
        input.hunks,
        input.moved_code,
        input.file_index,
        input.threads,
        input.pending,
        input.file_path,
        input.is_test_file,
        input.hide_resolved,
        Some(input.ci_map),
    );
    if !input.pr_substitutions.is_empty() {
        let lines = input
            .pr_substitutions
            .substitution_lines(input.file_path, input.hunks);
        crate::pipeline::annotate::apply_pr_substitutions(&mut annotated, &lines);
    }
    annotated
}

pub fn run_annotation_breadcrumbs(
    hunks: &[DiffHunk],
    file_path: &str,
    worktree_path: Option<&Path>,
    ctx: &PipelineContext,
) -> Result<Vec<Option<String>>> {
    crate::telemetry::observe_pipeline("annotation", || {
        Ok(file_breadcrumbs(hunks, file_path, worktree_path, ctx))
    })
}

fn input_breadcrumbs(input: &AnnotationInput<'_>, ctx: &PipelineContext) -> Vec<Option<String>> {
    file_breadcrumbs(input.hunks, input.file_path, input.worktree_path, ctx)
}

fn file_breadcrumbs(
    hunks: &[DiffHunk],
    file_path: &str,
    worktree_path: Option<&Path>,
    ctx: &PipelineContext,
) -> Vec<Option<String>> {
    let Some(analyzer) = ctx.source_analyzer() else {
        return Vec::new();
    };
    let Some(source) =
        worktree_path.and_then(|root| crate::local::read_file_content(root, file_path))
    else {
        return Vec::new();
    };
    compute_file_breadcrumbs(hunks, file_path, &source, analyzer)
}

struct AnnotateStage;

impl Stage<PreparedAnnotation, AnnotatedDiffBundle> for AnnotateStage {
    fn run(
        &self,
        input: PreparedAnnotation,
        _ctx: &PipelineContext,
    ) -> Result<AnnotatedDiffBundle> {
        let annotated = annotate_input(&AnnotationInput::from(&input));
        Ok(AnnotatedDiffBundle {
            prepared: input,
            annotated,
            breadcrumbs: Vec::new(),
        })
    }
}

struct AdaptiveContextStage;

impl Stage<AnnotatedDiffBundle, AnnotatedDiffBundle> for AdaptiveContextStage {
    fn run(
        &self,
        mut input: AnnotatedDiffBundle,
        _ctx: &PipelineContext,
    ) -> Result<AnnotatedDiffBundle> {
        if input.prepared.adaptive_context {
            apply_adaptive_context(&mut input.annotated);
        }
        Ok(input)
    }
}

struct BreadcrumbStage;

impl Stage<AnnotatedDiffBundle, AnnotatedDiffBundle> for BreadcrumbStage {
    fn run(
        &self,
        mut input: AnnotatedDiffBundle,
        ctx: &PipelineContext,
    ) -> Result<AnnotatedDiffBundle> {
        input.breadcrumbs = input_breadcrumbs(&AnnotationInput::from(&input.prepared), ctx);
        Ok(input)
    }
}

#[cfg(test)]
mod tests {
    use super::super::annotate::annotate_diff;
    use super::*;
    use crate::moved::MovedCodeMap;
    use crate::pipeline::types::AnnotatedLineKind;
    use crate::types::{DiffHunk, DiffLine};

    struct SampleAnalyzer;
    impl crate::source::SourceAnalyzer for SampleAnalyzer {
        fn scopes(
            &self,
            _: &str,
            _: &str,
            rows: &[usize],
        ) -> Vec<Option<crate::source::ScopePath>> {
            rows.iter()
                .map(|_| {
                    Some(crate::source::ScopePath {
                        segments: vec![crate::source::ScopeSegment {
                            kind: "fn".into(),
                            name: "sample".into(),
                        }],
                    })
                })
                .collect()
        }
        fn imports(&self, _: &str, _: &str) -> Vec<String> {
            Vec::new()
        }
        fn resolve_imports(
            &self,
            _: &[&str],
            _: &[crate::source::FileImports],
        ) -> Vec<(usize, usize)> {
            Vec::new()
        }
    }
    fn context() -> PipelineContext {
        PipelineContext::with_source_analyzer(std::sync::Arc::new(SampleAnalyzer))
    }

    fn sample_request() -> AnnotationRequest {
        AnnotationRequest {
            hunks: vec![DiffHunk {
                header: "@@ -1,2 +1,2 @@".to_string(),
                lines: vec![
                    DiffLine::Removed("let old_name = foo(old_name);".to_string()),
                    DiffLine::Added("let new_name = foo(new_name);".to_string()),
                ],
            }],
            moved_code: MovedCodeMap::empty(),
            pr_substitutions: Default::default(),
            file_index: 0,
            threads: Vec::new(),
            pending: Vec::new(),
            file_path: "src/sample.rs".to_string(),
            is_test_file: false,
            hide_resolved: false,
            ci_map: Default::default(),
            adaptive_context: false,
            worktree_path: None,
        }
    }

    #[test]
    fn pr_substitution_lines_are_low_signal_unless_they_declare_public_api() {
        let files = vec![
            crate::types::DiffFile::from_patch(
                "src/core.rs",
                "@@ -1,1 +1,1 @@\n-pub fn load_config() -> Config {\n+pub fn read_config() -> Config {",
                "modified",
            ),
            crate::types::DiffFile::from_patch(
                "src/main.rs",
                "@@ -1,4 +1,4 @@\n-    let config = load_config();\n+    let config = read_config();\n-pub fn reload() -> Config { load_config() }\n+pub fn reload() -> Config { read_config() }",
                "modified",
            ),
        ];
        let pr_substitutions =
            crate::pipeline::substitution::detect_pr_substitutions(&files, false);
        let req = AnnotationRequest {
            hunks: files[1].hunks.clone(),
            file_path: files[1].path.clone(),
            pr_substitutions,
            ..sample_request()
        };

        let bundle = run_default_annotation_pipeline(req.clone(), &context()).unwrap();
        let (borrowed, _) = run_default_annotation_pipeline_borrowed(
            AnnotationInput::from(&PreparedAnnotation::from(req)),
            &context(),
        )
        .unwrap();

        for annotated in [&bundle.annotated, &borrowed] {
            let importance = |text: &str| {
                annotated
                    .lines
                    .iter()
                    .find(|line| line.content.contains(text))
                    .map(|line| (line.importance, line.is_substitution))
                    .unwrap()
            };
            assert_eq!(
                importance("let config = load_config"),
                (crate::pipeline::types::LineImportance::Low, true)
            );
            assert_eq!(
                importance("let config = read_config"),
                (crate::pipeline::types::LineImportance::Low, true)
            );
            assert_eq!(
                importance("{ read_config() }").0,
                crate::pipeline::types::LineImportance::Critical
            );
        }
    }

    #[test]
    fn default_annotation_pipeline_matches_direct_annotation() {
        let req = sample_request();
        let bundle = run_default_annotation_pipeline(req.clone(), &context()).unwrap();

        let direct = annotate_diff(
            &req.hunks,
            &req.moved_code,
            req.file_index,
            &req.threads,
            &req.pending,
            &req.file_path,
            req.hide_resolved,
            Some(&req.ci_map),
        );

        let bundle_lines: Vec<_> = bundle
            .annotated
            .lines
            .iter()
            .map(|line| {
                (
                    line.diff_idx,
                    line.old_line,
                    line.new_line,
                    line.kind,
                    line.content.clone(),
                )
            })
            .collect();
        let direct_lines: Vec<_> = direct
            .lines
            .iter()
            .map(|line| {
                (
                    line.diff_idx,
                    line.old_line,
                    line.new_line,
                    line.kind,
                    line.content.clone(),
                )
            })
            .collect();

        assert_eq!(bundle_lines, direct_lines);
        assert!(bundle.breadcrumbs.is_empty());
        assert!(
            bundle
                .annotated
                .lines
                .iter()
                .any(|line| line.kind == AnnotatedLineKind::Removed)
        );
    }

    #[test]
    fn breadcrumb_stage_reads_worktree_source() {
        let temp = tempfile::tempdir().unwrap();
        let src_dir = temp.path().join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("sample.rs"),
            "fn sample() {\n    let value = 1;\n}\n",
        )
        .unwrap();

        let req = AnnotationRequest {
            hunks: vec![DiffHunk {
                header: "@@ -2,1 +2,1 @@".to_string(),
                lines: vec![DiffLine::Context("    let value = 1;".to_string())],
            }],
            worktree_path: Some(temp.path().to_path_buf()),
            ..sample_request()
        };

        let bundle = run_default_annotation_pipeline(req, &context()).unwrap();
        assert_eq!(bundle.breadcrumbs, vec![Some("fn sample".to_string())]);
    }
    #[test]
    fn borrowed_annotation_matches_owned_pipeline_inputs() {
        use crate::pipeline::ci::{AnnotationLevel, CiAnnotation};
        use crate::types::{CommentThread, PendingReviewComment};
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("sample.rs"),
            "fn sample() {\n let value = 2;\n}\n",
        )
        .unwrap();
        let mut req = sample_request();
        req.file_path = "sample.rs".into();
        req.worktree_path = Some(temp.path().to_path_buf());
        req.threads = [false, true]
            .into_iter()
            .map(|is_resolved| CommentThread {
                node_id: format!("thread-{is_resolved}"),
                path: "sample.rs".into(),
                line: Some(1),
                original_line: None,
                side: "RIGHT".into(),
                comments: Vec::new(),
                is_resolved,
                is_outdated: false,
            })
            .collect();
        req.pending = vec![PendingReviewComment {
            id: 0,
            path: "sample.rs".into(),
            line: Some(1),
            side: "RIGHT".into(),
            body: "pending".into(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        }];
        req.ci_map.insert(
            "sample.rs".into(),
            vec![CiAnnotation {
                path: "sample.rs".into(),
                start_line: 1,
                end_line: 1,
                level: AnnotationLevel::Warning,
                message: "warning".into(),
                title: "title".into(),
                check_name: "check".into(),
            }],
        );
        for adaptive in [false, true] {
            for hide_resolved in [false, true] {
                req.adaptive_context = adaptive;
                req.hide_resolved = hide_resolved;
                let owned = run_default_annotation_pipeline(req.clone(), &context()).unwrap();
                let prepared = PreparedAnnotation::from(req.clone());
                let (borrowed, breadcrumbs) = run_default_annotation_pipeline_borrowed(
                    AnnotationInput::from(&prepared),
                    &context(),
                )
                .unwrap();
                assert_eq!(
                    format!("{:?}", borrowed.lines),
                    format!("{:?}", owned.annotated.lines)
                );
                assert_eq!(
                    format!("{:?}", borrowed.paired_blocks),
                    format!("{:?}", owned.annotated.paired_blocks)
                );
                assert_eq!(
                    format!("{:?}", borrowed.substitutions),
                    format!("{:?}", owned.annotated.substitutions)
                );
                assert_eq!(borrowed.comment_map, owned.annotated.comment_map);
                assert_eq!(borrowed.pending_map, owned.annotated.pending_map);
                assert_eq!(breadcrumbs, owned.breadcrumbs);
            }
        }
    }
    #[test]
    fn annotation_breadcrumbs_match_full_pipeline_for_source_availability() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("sample.rs"),
            "fn sample() {\n let value = 1;\n}\n",
        )
        .unwrap();
        for path in ["sample.rs", "missing.rs"] {
            for root in [None, Some(temp.path())] {
                for ignore_whitespace in [false, true] {
                    let mut req = sample_request();
                    req.file_path = path.into();
                    req.hunks =
                        super::super::preprocess::preprocess_hunks(&req.hunks, ignore_whitespace)
                            .into_owned();
                    req.worktree_path = root.map(std::path::Path::to_path_buf);
                    let expected = run_default_annotation_pipeline(req.clone(), &context())
                        .unwrap()
                        .breadcrumbs;
                    let actual =
                        run_annotation_breadcrumbs(&req.hunks, path, root, &context()).unwrap();
                    assert_eq!(actual, expected);
                }
            }
        }
    }
    #[test]
    fn annotation_without_analyzer_has_no_breadcrumbs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/sample.rs"),
            "fn sample() {\n action();\n}\n",
        )
        .unwrap();
        let mut req = sample_request();
        req.worktree_path = Some(dir.path().to_path_buf());
        let result = run_default_annotation_pipeline(req, &PipelineContext::default()).unwrap();
        assert!(result.breadcrumbs.is_empty());
    }
}
