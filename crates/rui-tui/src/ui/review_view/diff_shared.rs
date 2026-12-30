use ratatui::style::Color;
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;

use crate::types::{CommentTarget, CommentThread, ReactionTarget};

use super::helpers::wrap_line;
use super::markdown::cached_markdown_to_lines;
use super::syntax::fg_comment_body;

/// Build parallel reply and reaction cursor targets for every rendered row of a
/// review comment thread. Shared by unified and side-by-side diff layouts so
/// their cursor target alignment never drifts.
pub(super) fn comment_thread_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
    card_bg: Option<Color>,
) -> (Vec<CommentTarget>, Vec<Option<ReactionTarget>>) {
    let mut reply_targets = Vec::new();
    let mut reaction_targets = Vec::new();
    let first_reply = thread
        .comments
        .first()
        .map(|comment| CommentTarget::Reply {
            comment_id: comment.id,
        })
        .unwrap_or(CommentTarget::None);
    let first_reaction = thread
        .comments
        .first()
        .map(|comment| ReactionTarget::ReviewComment(comment.id));

    reply_targets.push(first_reply.clone());
    reaction_targets.push(first_reaction.clone());

    for (ci, comment) in thread.comments.iter().enumerate() {
        let comment_reply = CommentTarget::Reply {
            comment_id: comment.id,
        };
        let comment_reaction = Some(ReactionTarget::ReviewComment(comment.id));

        if ci > 0 {
            reply_targets.push(comment_reply.clone());
            reaction_targets.push(comment_reaction.clone());
        }

        reply_targets.push(comment_reply.clone());
        reaction_targets.push(comment_reaction.clone());

        let bar_width = if ci > 0 { 4 } else { 2 };
        let body_width = wrap_width.saturating_sub(bar_width);
        for md_line in cached_markdown_to_lines(
            &comment.body,
            fg_comment_body(),
            card_bg,
            comments_version,
            syntax_ctx,
        ) {
            let wrapped_count = wrap_line(md_line, body_width).len();
            reply_targets.extend(std::iter::repeat_n(comment_reply.clone(), wrapped_count));
            reaction_targets.extend(std::iter::repeat_n(comment_reaction.clone(), wrapped_count));
        }

        if !comment.reactions.is_empty() {
            reply_targets.push(comment_reply.clone());
            reply_targets.push(comment_reply);
            reaction_targets.push(comment_reaction.clone());
            reaction_targets.push(comment_reaction);
        }
    }

    reply_targets.push(first_reply);
    reaction_targets.push(first_reaction);
    (reply_targets, reaction_targets)
}
