use std::collections::{HashMap, HashSet};

use crate::types::{CommentThread, PrComment, PrCommentType, PrCommit, TimelineEntry};

pub fn build_timeline(
    comments: &[PrComment],
    threads_by_path: &HashMap<String, Vec<CommentThread>>,
    commits: &[PrCommit],
) -> Vec<TimelineEntry> {
    let mut entries = Vec::new();
    let mut matched_review_ids = HashSet::new();

    for comment in comments {
        match &comment.comment_type {
            PrCommentType::IssueComment => entries.push(TimelineEntry::IssueComment {
                is_minimized: comment.is_minimized,
                id: comment.id,
                author: comment.author.clone(),
                body: comment.body.clone(),
                created_at: comment.created_at.clone(),
                reactions: comment.reactions.clone(),
            }),
            PrCommentType::ReviewSummary(state) => {
                let review_id = comment.review_id.unwrap_or(0);
                if review_id != 0 {
                    matched_review_ids.insert(review_id);
                }
                let threads = threads_by_path
                    .values()
                    .flat_map(|threads| threads.iter())
                    .filter(|thread| {
                        review_id != 0
                            && thread.comments.first().and_then(|reply| reply.review_id)
                                == Some(review_id)
                    })
                    .cloned()
                    .collect();
                entries.push(TimelineEntry::ReviewSummary {
                    is_minimized: comment.is_minimized,
                    review_id,
                    author: comment.author.clone(),
                    body: comment.body.clone(),
                    state: state.clone(),
                    submitted_at: comment.created_at.clone(),
                    threads,
                });
            }
        }
    }

    let mut orphan_threads = threads_by_path
        .values()
        .flat_map(|threads| threads.iter())
        .filter(|thread| {
            !thread
                .comments
                .first()
                .and_then(|comment| comment.review_id)
                .is_some_and(|id| matched_review_ids.contains(&id))
        })
        .cloned()
        .collect::<Vec<_>>();
    orphan_threads.sort_by(|a, b| {
        let a_timestamp = a
            .comments
            .first()
            .map_or("", |comment| comment.created_at.as_str());
        let b_timestamp = b
            .comments
            .first()
            .map_or("", |comment| comment.created_at.as_str());
        a_timestamp.cmp(b_timestamp)
    });
    for thread in orphan_threads {
        let first = thread.comments.first();
        entries.push(TimelineEntry::ReviewSummary {
            is_minimized: false,
            review_id: 0,
            author: first.map_or(String::new(), |comment| comment.author.clone()),
            body: String::new(),
            state: "COMMENTED".into(),
            submitted_at: first.map_or(String::new(), |comment| comment.created_at.clone()),
            threads: vec![thread],
        });
    }

    for commit in commits {
        entries.push(TimelineEntry::CommitEvent {
            short_sha: commit.short_sha.clone(),
            author: commit.author.clone(),
            message_headline: commit.message_headline.clone(),
            committed_at: commit.committed_at.clone(),
        });
    }

    entries.sort_by(|a, b| a.timestamp().cmp(b.timestamp()));
    entries
}

#[cfg(test)]
mod tests {
    use super::build_timeline;
    use crate::types::{CommentThread, PrComment, PrCommentType, TimelineEntry};
    use std::collections::HashMap;

    #[test]
    fn timeline_orders_comments_and_orphan_threads_by_timestamp() {
        let comment = PrComment {
            is_minimized: false,
            id: Some(7),
            node_id: String::new(),
            html_url: String::new(),
            author: "author".into(),
            body: "Issue comment".into(),
            created_at: "2026-01-02T00:00:00Z".into(),
            updated_at: String::new(),
            comment_type: PrCommentType::IssueComment,
            review_id: None,
            commit_id: None,
            reactions: HashMap::new(),
        };
        let thread = CommentThread {
            node_id: "thread".into(),
            path: "README.md".into(),
            line: Some(1),
            original_line: None,
            side: "RIGHT".into(),
            comments: vec![crate::types::ReviewComment {
                id: 9,
                node_id: "comment".into(),
                html_url: String::new(),
                review_id: None,
                author: "reviewer".into(),
                body: "Inline".into(),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: String::new(),
                path: "README.md".into(),
                line: Some(1),
                original_line: None,
                side: "RIGHT".into(),
                is_minimized: false,
                reactions: HashMap::new(),
            }],
            is_resolved: false,
            is_outdated: false,
        };
        let threads = HashMap::from([("README.md".into(), vec![thread])]);
        let timeline = build_timeline(&[comment], &threads, &[]);
        assert_eq!(timeline.len(), 2);
        assert!(matches!(
            timeline[0],
            TimelineEntry::ReviewSummary { review_id: 0, .. }
        ));
        assert!(matches!(
            timeline[1],
            TimelineEntry::IssueComment { id: Some(7), .. }
        ));
    }
}
