use rui_core::pipeline::{
    local_diff_pipeline::run_default_local_diff_pipeline,
    model::{LocalDiffRequest, PipelineContext},
};
use rui_core::review::ReviewSession;
use rui_core::types::{CommentTarget, ReviewEvent};

#[test]
fn local_diff_and_review_requests_work_without_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "test"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "commit.gpgSign", "false"]);
    std::fs::write(dir.path().join("file.rs"), "fn before() {}\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "base"]);
    std::fs::write(dir.path().join("file.rs"), "fn after() {}\n").unwrap();
    let diff = run_default_local_diff_pipeline(
        LocalDiffRequest {
            local_repo: rui_core::local::LocalRepo {
                root: dir.path().into(),
                owner: "owner".into(),
                repo: "repo".into(),
            },
            base_sha: "HEAD".into(),
            head_sha: None,
            context_lines: 3,
            auto_generated: vec![],
            test_patterns: vec![],
            generated_patterns: vec![],
            documentation_patterns: vec![],
            include_local_generated_patterns: false,
            log: None,
        },
        &PipelineContext::default(),
    )
    .unwrap();
    assert_eq!(diff.files[0].path, "file.rs");
    let mut review = ReviewSession::default();
    review.head_sha = Some("head".into());
    review.start();
    review.save_draft("file.rs".into(), "draft".into());
    assert_eq!(review.take_draft("file.rs").as_deref(), Some("draft"));
    review
        .add_comment(
            CommentTarget::Line {
                path: "file.rs".into(),
                line: 1,
                side: "RIGHT".into(),
                start_line: None,
                start_side: None,
            },
            "comment".into(),
        )
        .unwrap();
    let key = ("owner".into(), "repo".into(), 1);
    let post = review.post_request(key.clone(), CommentTarget::PrLevel, "body".into());
    assert_eq!(post.head_sha.as_deref(), Some("head"));
    let submit = review.submit_request(key, ReviewEvent::Comment, "summary".into());
    assert_eq!(submit.comments[0].body, "comment");
    assert_eq!(submit.head_sha, "head");
    assert!(!review.reviewing);
    assert!(review.pending_comments.is_empty());
    review.start();
    review.cancel();
    assert!(!review.reviewing);
}

#[test]
fn cancellation_preserves_head_and_drafts_and_requests_capture_ranges() {
    let mut review = ReviewSession::default();
    review.head_sha = Some("head".into());
    review.save_draft("target".into(), "draft".into());
    review.start();
    review
        .add_comment(
            CommentTarget::Line {
                path: "file.rs".into(),
                line: 10,
                side: "RIGHT".into(),
                start_line: Some(5),
                start_side: Some("RIGHT".into()),
            },
            "range".into(),
        )
        .unwrap();
    let key = ("owner".into(), "repo".into(), 1);
    let request = review.submit_request(key.clone(), ReviewEvent::RequestChanges, "summary".into());
    review.head_sha = Some("later-head".into());
    assert_eq!(request.key, key);
    assert_eq!(request.head_sha, "head");
    assert_eq!(request.comments[0].start_line, Some(5));
    assert_eq!(request.comments[0].start_side.as_deref(), Some("RIGHT"));
    review.start();
    review
        .add_comment(
            CommentTarget::File {
                path: "file.rs".into(),
            },
            "discard".into(),
        )
        .unwrap();
    review.cancel();
    assert!(review.pending_comments.is_empty());
    assert_eq!(review.head_sha.as_deref(), Some("later-head"));
    assert_eq!(review.take_draft("target").as_deref(), Some("draft"));
}

#[test]
fn viewed_refresh_preserves_local_progress_until_files_are_replaced() {
    let mut files = rui_core::types::parse_git_diff(
        "diff --git a/file.rs b/file.rs\n--- a/file.rs\n+++ b/file.rs\n@@ -1 +1 @@\n-before\n+after\n",
    );
    assert!(!rui_core::review::toggle_file_viewed(&mut files, 0).unwrap());
    let viewed = std::collections::HashMap::new();
    rui_core::review::apply_viewed_files(&mut files, &viewed, false);
    assert!(files[0].viewed);
    rui_core::review::apply_viewed_files(&mut files, &viewed, true);
    assert!(!files[0].viewed);
}

#[test]
fn pending_replies_survive_request_creation_and_removal() {
    let mut review = ReviewSession::default();
    review.start();
    let comment = rui_core::types::PendingReviewComment {
        id: 0,
        path: "file.rs".into(),
        line: Some(10),
        side: "RIGHT".into(),
        body: "reply".into(),
        start_line: None,
        start_side: None,
        in_reply_to: Some(42),
    };
    review.add_pending_comment(comment.clone());
    assert_eq!(review.remove_comment(0).in_reply_to, Some(42));
    review.add_pending_comment(comment);
    let request = review.submit_request(
        ("owner".into(), "repo".into(), 1),
        ReviewEvent::Comment,
        String::new(),
    );
    assert_eq!(request.comments[0].in_reply_to, Some(42));
    assert_eq!(request.comments[0].body, "reply");
}

#[test]
fn removal_replaces_draft_and_auto_merge_mutations_for_every_source() {
    use rui_core::types::{PrMutationChange, PrMutationSource, record_pr_mutation};
    let key = ("owner".into(), "repo".into(), 1);
    let mut mutations = Vec::new();
    record_pr_mutation(&mut mutations, &key, PrMutationChange::Draft(true));
    assert_eq!(mutations.len(), 4);
    record_pr_mutation(&mut mutations, &key, PrMutationChange::AutoMerge(true));
    assert!(
        mutations
            .iter()
            .filter(|m| m.source != PrMutationSource::Checks)
            .all(|m| m.draft == Some(true) && m.auto_merge_enabled == Some(true))
    );
    record_pr_mutation(&mut mutations, &key, PrMutationChange::Removed);
    assert_eq!(mutations.len(), 3);
    assert!(mutations.iter().all(|m| m.removed
        && m.draft.is_none()
        && m.auto_merge_enabled.is_none()
        && m.source != PrMutationSource::Checks));
}
