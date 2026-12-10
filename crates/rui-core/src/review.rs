use crate::{
    github::client::{self, DiffData},
    types::{CommentTarget, PendingReviewComment, ReviewEvent},
};
use anyhow::Result;
use std::collections::HashMap;

pub type PullRequestKey = (String, String, u64);

#[derive(Default)]
pub struct ReviewSession {
    pub head_sha: Option<String>,
    pub reviewing: bool,
    pub pending_comments: Vec<PendingReviewComment>,
    pub comment_drafts: HashMap<String, String>,
    last_draft_id: u64,
}

pub struct PostCommentRequest {
    pub key: PullRequestKey,
    pub head_sha: Option<String>,
    pub target: CommentTarget,
    pub body: String,
}

pub struct SubmitReviewRequest {
    pub key: PullRequestKey,
    pub head_sha: String,
    pub event: ReviewEvent,
    pub body: String,
    pub comments: Vec<PendingReviewComment>,
}

impl ReviewSession {
    pub fn start(&mut self) {
        self.reviewing = true;
    }
    pub fn cancel(&mut self) {
        self.pending_comments.clear();
        self.reviewing = false;
    }
    pub fn save_draft(&mut self, key: String, body: String) {
        self.comment_drafts.insert(key, body);
    }
    pub fn take_draft(&mut self, key: &str) -> Option<String> {
        self.comment_drafts.remove(key)
    }
    pub fn add_pending_comment(&mut self, mut comment: PendingReviewComment) -> u64 {
        self.last_draft_id += 1;
        comment.id = self.last_draft_id;
        self.pending_comments.push(comment);
        self.last_draft_id
    }
    pub fn remove_comment(&mut self, index: usize) -> PendingReviewComment {
        self.pending_comments.remove(index)
    }
    pub fn pending_comment_mut(&mut self, id: u64) -> Option<&mut PendingReviewComment> {
        self.pending_comments
            .iter_mut()
            .find(|comment| comment.id == id)
    }
    pub fn remove_pending_comment(&mut self, id: u64) -> Option<PendingReviewComment> {
        let index = self
            .pending_comments
            .iter()
            .position(|comment| comment.id == id)?;
        Some(self.pending_comments.remove(index))
    }
    pub fn add_comment(&mut self, target: CommentTarget, body: String) -> Option<u64> {
        Some(self.add_pending_comment(pending_review_comment_from_target(&target, body)?))
    }
    pub fn post_request(
        &self,
        key: PullRequestKey,
        target: CommentTarget,
        body: String,
    ) -> PostCommentRequest {
        PostCommentRequest {
            key,
            head_sha: self.head_sha.clone(),
            target,
            body,
        }
    }
    pub fn submit_request(
        &mut self,
        key: PullRequestKey,
        event: ReviewEvent,
        body: String,
    ) -> SubmitReviewRequest {
        self.reviewing = false;
        SubmitReviewRequest {
            key,
            head_sha: self.head_sha.clone().unwrap_or_default(),
            event,
            body,
            comments: std::mem::take(&mut self.pending_comments),
        }
    }
}

pub fn pending_review_comment_from_target(
    target: &CommentTarget,
    body: String,
) -> Option<PendingReviewComment> {
    Some(match target {
        CommentTarget::File { path } => PendingReviewComment {
            id: 0,
            path: path.clone(),
            line: None,
            side: String::new(),
            body,
            start_line: None,
            start_side: None,
            in_reply_to: None,
        },
        CommentTarget::Line {
            path,
            line,
            side,
            start_line,
            start_side,
        } => PendingReviewComment {
            id: 0,
            path: path.clone(),
            line: Some(*line),
            side: side.clone(),
            body,
            start_line: *start_line,
            start_side: start_side.clone(),
            in_reply_to: None,
        },
        _ => return None,
    })
}

pub fn post_comment(request: PostCommentRequest) -> Result<DiffData> {
    let (owner, repo, number) = request.key;
    match request.target {
        CommentTarget::PrLevel => client::post_issue_comment(&owner, &repo, number, &request.body)?,
        CommentTarget::File { path } => client::post_line_comment(
            &owner,
            &repo,
            number,
            request.head_sha.as_deref().unwrap_or_default(),
            &path,
            None,
            "",
            &request.body,
            None,
            None,
        )?,
        CommentTarget::Line {
            path,
            line,
            side,
            start_line,
            start_side,
        } => client::post_line_comment(
            &owner,
            &repo,
            number,
            request.head_sha.as_deref().unwrap_or_default(),
            &path,
            Some(line),
            &side,
            &request.body,
            start_line,
            start_side.as_deref(),
        )?,
        CommentTarget::Reply { comment_id } => {
            client::post_reply_comment(&owner, &repo, number, comment_id, &request.body)?
        }
        CommentTarget::None => (),
    }
    client::fetch_after_post(&owner, &repo, number)
}

pub fn submit_review(request: SubmitReviewRequest) -> Result<DiffData> {
    let (owner, repo, number) = request.key;
    client::submit_review(
        &owner,
        &repo,
        number,
        &request.head_sha,
        request.event.label(),
        &request.body,
        &request.comments,
    )?;
    client::fetch_after_post(&owner, &repo, number)
}

pub fn toggle_file_viewed(files: &mut [crate::types::DiffFile], index: usize) -> Option<bool> {
    let file = files.get_mut(index)?;
    let was_viewed = file.viewed;
    file.viewed = !was_viewed;
    Some(was_viewed)
}

pub fn apply_viewed_files(
    files: &mut [crate::types::DiffFile],
    viewed: &HashMap<String, bool>,
    replace: bool,
) {
    for file in files {
        let api_viewed = viewed.get(&file.path).copied().unwrap_or(false);
        file.viewed = if replace {
            api_viewed
        } else {
            file.viewed || api_viewed
        };
    }
}

pub fn restore_viewed_files(
    files: &mut [crate::types::DiffFile],
    viewed: &std::collections::HashSet<String>,
) {
    for file in files {
        file.viewed |= viewed.contains(&file.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_comment(path: &str) -> PendingReviewComment {
        pending_review_comment_from_target(&CommentTarget::File { path: path.into() }, "b".into())
            .unwrap()
    }

    fn draft_ids(review: &ReviewSession) -> Vec<(u64, String)> {
        review
            .pending_comments
            .iter()
            .map(|comment| (comment.id, comment.path.clone()))
            .collect()
    }

    #[test]
    fn draft_ids_survive_other_drafts_coming_and_going_and_are_never_reused() {
        let mut review = ReviewSession::default();
        let a = review.add_pending_comment(file_comment("a"));
        let b = review.add_pending_comment(file_comment("b"));
        let c = review.add_pending_comment(file_comment("c"));
        assert!(a != b && b != c && a != c);

        assert_eq!(review.remove_pending_comment(a).unwrap().path, "a");
        assert_eq!(review.remove_pending_comment(a), None);
        review.pending_comment_mut(c).unwrap().body = "edited".into();
        let d = review.add_pending_comment(file_comment("d"));
        assert_eq!(
            draft_ids(&review),
            [(b, "b".into()), (c, "c".into()), (d, "d".into())]
        );
        assert_eq!(review.pending_comments[1].body, "edited");

        review.cancel();
        let after_cancel = review.add_pending_comment(file_comment("e"));
        review.submit_request(
            ("o".into(), "r".into(), 1),
            ReviewEvent::Comment,
            String::new(),
        );
        let after_submit = review.add_pending_comment(file_comment("f"));
        for id in [after_cancel, after_submit] {
            assert!(![a, b, c, d].contains(&id));
        }
        assert_ne!(after_cancel, after_submit);
        assert_eq!(review.pending_comment_mut(b), None);
    }
}
