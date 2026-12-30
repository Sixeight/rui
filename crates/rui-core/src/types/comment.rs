use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum ReactionTarget {
    ReviewComment(u64),
    IssueComment(u64),
    PullRequest(u64),
}

#[derive(Debug, Clone)]
pub struct ReviewComment {
    pub is_minimized: bool,
    pub id: u64,
    pub node_id: String,
    pub html_url: String,
    pub review_id: Option<u64>,
    pub author: String,
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
    pub path: String,
    pub line: Option<u64>,
    pub original_line: Option<u64>,
    pub side: String,
    pub reactions: HashMap<String, u64>,
}

impl ReviewComment {
    pub fn effective_updated_at(&self) -> &str {
        if self.updated_at.is_empty() {
            &self.created_at
        } else {
            &self.updated_at
        }
    }
}

#[derive(Debug, Clone)]
pub struct CommentThread {
    pub node_id: String,
    pub path: String,
    pub line: Option<u64>,
    pub original_line: Option<u64>,
    pub side: String,
    pub comments: Vec<ReviewComment>,
    pub is_resolved: bool,
    pub is_outdated: bool,
}

impl CommentThread {}

#[derive(Debug, Clone)]
pub struct PrComment {
    pub is_minimized: bool,
    pub id: Option<u64>,
    pub node_id: String,
    pub html_url: String,
    pub author: String,
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
    pub comment_type: PrCommentType,
    pub review_id: Option<u64>,
    pub commit_id: Option<String>,
    pub reactions: HashMap<String, u64>,
}

impl PrComment {
    pub fn effective_updated_at(&self) -> &str {
        if self.updated_at.is_empty() {
            &self.created_at
        } else {
            &self.updated_at
        }
    }
}

#[derive(Debug, Clone)]
pub enum PrCommentType {
    IssueComment,
    ReviewSummary(String),
}

#[derive(Debug, Clone)]
pub enum TimelineEntry {
    IssueComment {
        is_minimized: bool,
        id: Option<u64>,
        author: String,
        body: String,
        created_at: String,
        reactions: HashMap<String, u64>,
    },
    ReviewSummary {
        is_minimized: bool,
        #[allow(dead_code)]
        review_id: u64,
        author: String,
        body: String,
        state: String,
        submitted_at: String,
        threads: Vec<CommentThread>,
    },
    CommitEvent {
        short_sha: String,
        author: String,
        message_headline: String,
        committed_at: String,
    },
}

impl TimelineEntry {
    pub fn timestamp(&self) -> &str {
        match self {
            Self::IssueComment { created_at, .. } => created_at,
            Self::ReviewSummary { submitted_at, .. } => submitted_at,
            Self::CommitEvent { committed_at, .. } => committed_at,
        }
    }
}

/// Format an ISO 8601 timestamp in local time: "2024-01-15T14:30:00Z" → "2024-01-15 23:30" (JST)
pub fn format_datetime(iso: &str) -> String {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    format_datetime_with_offset(iso, offset)
}

fn format_datetime_with_offset(iso: &str, offset: time::UtcOffset) -> String {
    match time::OffsetDateTime::parse(iso, &time::format_description::well_known::Rfc3339) {
        Ok(dt) => {
            let local = dt.to_offset(offset);
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                local.year(),
                local.month() as u8,
                local.day(),
                local.hour(),
                local.minute()
            )
        }
        Err(_) => match (iso.get(..10), iso.get(11..16)) {
            (Some(date), Some(time)) => format!("{date} {time}"),
            (Some(date), None) => date.to_string(),
            _ => iso.to_string(),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReviewComment {
    pub id: u64,
    pub path: String,
    pub line: Option<u64>,
    pub side: String,
    pub body: String,
    pub start_line: Option<u64>,
    pub start_side: Option<String>,
    pub in_reply_to: Option<u64>,
}

impl PendingReviewComment {}

#[cfg(test)]
mod tests {
    use super::*;
    use time::UtcOffset;

    #[test]
    fn format_datetime_converts_utc_to_local_offset() {
        let jst = UtcOffset::from_hms(9, 0, 0).unwrap();
        assert_eq!(
            format_datetime_with_offset("2024-01-15T14:30:00Z", jst),
            "2024-01-15 23:30"
        );
        assert_eq!(
            format_datetime_with_offset("2024-01-15T20:00:00Z", jst),
            "2024-01-16 05:00"
        );
    }

    #[test]
    fn format_datetime_keeps_unparseable_iso_sliced() {
        assert_eq!(format_datetime("not-a-date"), "not-a-date");
        assert_eq!(format_datetime("2024-01-15"), "2024-01-15");
    }

    #[test]
    fn format_datetime_does_not_split_multibyte_characters() {
        assert_eq!(format_datetime("日本語日本語"), "日本語日本語");
        assert_eq!(format_datetime("あいうえお"), "あいうえお");
    }
}
