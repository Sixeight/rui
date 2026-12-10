use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::repo_status::RepoStatus;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteCommand {
    SetMuted {
        pr: u64,
        muted: bool,
    },
    MoveToSection {
        prs: Vec<u64>,
        #[serde(default)]
        section: Option<String>,
    },
    ListSections,
    ListPrs {
        #[serde(default)]
        section: Option<String>,
    },
    MarkSeen {
        prs: Vec<u64>,
    },
    RenameSection {
        name: String,
        new_name: String,
    },
    DeleteSection {
        name: String,
    },
    MoveSection {
        name: String,
        position: usize,
    },
    Refresh,
    CurrentView,
    OpenPr {
        pr: u64,
    },
    ShowFile {
        path: String,
        #[serde(default)]
        line: Option<u64>,
    },
    Notify {
        message: String,
    },
    PrFiles {
        pr: u64,
    },
    ReviewThreads {
        pr: u64,
    },
    DraftComment {
        pr: u64,
        path: String,
        #[serde(default)]
        line: Option<u64>,
        #[serde(default)]
        start_line: Option<u64>,
        body: String,
    },
    UpdateDraft {
        pr: u64,
        draft_id: u64,
        body: String,
    },
    DeleteDraft {
        pr: u64,
        draft_id: u64,
    },
    PrAgent {
        pr: u64,
        #[serde(default)]
        instruction: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrList {
    pub fetched_at: Option<u64>,
    #[serde(default)]
    pub refreshing: bool,
    #[serde(flatten)]
    pub status: RepoStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovedCodeStatus {
    Detected,
    Running,
    SkippedForLargePr,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedBlockSummary {
    pub partner_path: String,
    pub partner_start_line: u64,
    pub partner_end_line: u64,
    pub lines: usize,
    pub similarity_percent: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageChange {
    pub name: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockfileChanges {
    pub updated: Vec<PackageChange>,
    pub added: Vec<PackageChange>,
    pub removed: Vec<PackageChange>,
}

impl From<&crate::diff_analysis::lockfile::LockFileSummary> for LockfileChanges {
    fn from(summary: &crate::diff_analysis::lockfile::LockFileSummary) -> Self {
        let package = |name: &str, from: Option<&str>, to: Option<&str>| PackageChange {
            name: name.to_string(),
            from: from.map(str::to_string),
            to: to.map(str::to_string),
        };
        Self {
            updated: summary
                .updates
                .iter()
                .map(|update| package(&update.name, Some(&update.from), Some(&update.to)))
                .collect(),
            added: summary
                .added
                .iter()
                .map(|info| package(&info.name, None, Some(&info.version)))
                .collect(),
            removed: summary
                .removed
                .iter()
                .map(|info| package(&info.name, Some(&info.version), None))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub status: String,
    pub added: usize,
    pub removed: usize,
    pub truncated: bool,
    pub viewed: bool,
    pub generated: bool,
    pub category: String,
    pub moved_lines: usize,
    /// Changed lines left after blank lines, comments, imports, moved code,
    /// and PR-wide renames are set aside. `None` when the patch is truncated.
    #[serde(default)]
    pub signal_lines: Option<usize>,
    #[serde(default)]
    pub renamed_lines: usize,
    pub moved_blocks: Vec<MovedBlockSummary>,
    pub lockfile: Option<LockfileChanges>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrFiles {
    pub pr: u64,
    pub moved_code: MovedCodeStatus,
    pub files: Vec<PrFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "screen", rename_all = "snake_case")]
pub enum CurrentView {
    PrList { selected_pr: Option<u64> },
    Review(ReviewView),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewView {
    pub pr: u64,
    pub url: String,
    pub base_sha: Option<String>,
    pub head_sha: Option<String>,
    pub commits: ReviewedCommits,
    pub diff_loading: bool,
    pub panel: ReviewPanel,
    pub file: Option<String>,
    pub cursor: Option<DiffCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewedCommits {
    All,
    Uncommitted,
    Commit { sha: String },
    SinceLastReview { sha: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewPanel {
    FileList,
    Diff,
    Conversation,
    Activity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffCursor {
    pub line: u64,
    pub start_line: Option<u64>,
    pub side: DiffSide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffSide {
    New,
    Old,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewThreads {
    pub pr: u64,
    pub threads: Vec<ReviewThread>,
    pub conversation: Vec<ConversationEntry>,
    pub pending_review: Vec<PendingDraft>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewThread {
    pub path: String,
    pub line: Option<u64>,
    pub original_line: Option<u64>,
    pub side: Option<DiffSide>,
    pub resolved: bool,
    pub outdated: bool,
    pub comments: Vec<ThreadComment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadComment {
    pub id: u64,
    pub author: String,
    pub body: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConversationEntry {
    Comment {
        author: String,
        body: String,
        created_at: String,
    },
    Review {
        state: String,
        author: String,
        body: String,
        created_at: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingDraft {
    pub draft_id: u64,
    pub path: String,
    pub line: Option<u64>,
    pub start_line: Option<u64>,
    pub side: Option<DiffSide>,
    pub in_reply_to: Option<u64>,
    pub body: String,
    pub agent_drafted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrAgent {
    pub pr: u64,
    pub session: String,
    pub state: PrAgentState,
    pub instruction: InstructionDelivery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrAgentState {
    AwaitingConfirmation,
    Queued,
    Starting,
    Working,
    Blocked,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstructionDelivery {
    None,
    FirstPrompt,
    NotSent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteReply {
    Done { message: String },
    Sections(Vec<String>),
    PullRequests(PrList),
    Files(PrFiles),
    View(CurrentView),
    Threads(ReviewThreads),
    Agent(PrAgent),
    Rejected(String),
}

pub fn control_socket_path(owner: &str, repo: &str) -> Option<PathBuf> {
    Some(crate::github::client::pr_cache_path(owner, repo)?.join("control.sock"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn commands_use_snake_case_names_on_the_wire() {
        let parse = |value: serde_json::Value| serde_json::from_value::<RemoteCommand>(value);
        assert_eq!(
            parse(json!({"set_muted": {"pr": 12, "muted": true}})).unwrap(),
            RemoteCommand::SetMuted {
                pr: 12,
                muted: true
            }
        );
        assert_eq!(
            parse(json!({"move_to_section": {"prs": [1, 2]}})).unwrap(),
            RemoteCommand::MoveToSection {
                prs: vec![1, 2],
                section: None
            }
        );
        assert_eq!(
            parse(json!("list_sections")).unwrap(),
            RemoteCommand::ListSections
        );
        assert!(parse(json!({"set_muted": {"pr": 12}})).is_err());
        assert_eq!(
            parse(json!({"mark_seen": {"prs": [3]}})).unwrap(),
            RemoteCommand::MarkSeen { prs: vec![3] }
        );
        assert_eq!(
            parse(json!({"rename_section": {"name": "a", "new_name": "b"}})).unwrap(),
            RemoteCommand::RenameSection {
                name: "a".into(),
                new_name: "b".into()
            }
        );
        assert_eq!(
            parse(json!({"delete_section": {"name": "a"}})).unwrap(),
            RemoteCommand::DeleteSection { name: "a".into() }
        );
        assert_eq!(
            parse(json!({"move_section": {"name": "a", "position": 0}})).unwrap(),
            RemoteCommand::MoveSection {
                name: "a".into(),
                position: 0
            }
        );
        assert!(parse(json!({"move_section": {"name": "a", "position": -1}})).is_err());
        assert_eq!(parse(json!("refresh")).unwrap(), RemoteCommand::Refresh);
        assert_eq!(
            parse(json!({"open_pr": {"pr": 4}})).unwrap(),
            RemoteCommand::OpenPr { pr: 4 }
        );
        assert_eq!(
            parse(json!({"show_file": {"path": "src/a.rs"}})).unwrap(),
            RemoteCommand::ShowFile {
                path: "src/a.rs".into(),
                line: None
            }
        );
        assert_eq!(
            parse(json!({"show_file": {"path": "src/a.rs", "line": 12}})).unwrap(),
            RemoteCommand::ShowFile {
                path: "src/a.rs".into(),
                line: Some(12)
            }
        );
        assert_eq!(
            parse(json!({"draft_comment": {"pr": 4, "path": "a.rs", "line": 3, "body": "b"}}))
                .unwrap(),
            RemoteCommand::DraftComment {
                pr: 4,
                path: "a.rs".into(),
                line: Some(3),
                start_line: None,
                body: "b".into()
            }
        );
        assert_eq!(
            parse(json!({"pr_files": {"pr": 4}})).unwrap(),
            RemoteCommand::PrFiles { pr: 4 }
        );
        assert_eq!(
            parse(json!("current_view")).unwrap(),
            RemoteCommand::CurrentView
        );
        assert_eq!(
            parse(json!({"review_threads": {"pr": 4}})).unwrap(),
            RemoteCommand::ReviewThreads { pr: 4 }
        );
        assert_eq!(
            parse(json!({"update_draft": {"pr": 4, "draft_id": 2, "body": "b"}})).unwrap(),
            RemoteCommand::UpdateDraft {
                pr: 4,
                draft_id: 2,
                body: "b".into()
            }
        );
        assert_eq!(
            parse(json!({"delete_draft": {"pr": 4, "draft_id": 2}})).unwrap(),
            RemoteCommand::DeleteDraft { pr: 4, draft_id: 2 }
        );
        assert_eq!(
            parse(json!({"pr_agent": {"pr": 4}})).unwrap(),
            RemoteCommand::PrAgent {
                pr: 4,
                instruction: None
            }
        );
        assert_eq!(
            parse(json!({"pr_agent": {"pr": 4, "instruction": "fix CI"}})).unwrap(),
            RemoteCommand::PrAgent {
                pr: 4,
                instruction: Some("fix CI".into())
            }
        );
        assert_eq!(
            parse(json!({"notify": {"message": "hi"}})).unwrap(),
            RemoteCommand::Notify {
                message: "hi".into()
            }
        );
        assert_eq!(
            parse(json!({"list_prs": {}})).unwrap(),
            RemoteCommand::ListPrs { section: None }
        );
        assert_eq!(
            parse(json!({"list_prs": {"section": "Later"}})).unwrap(),
            RemoteCommand::ListPrs {
                section: Some("Later".into())
            }
        );
    }

    #[test]
    fn replies_round_trip_as_single_json_lines() {
        for reply in [
            RemoteReply::Done {
                message: "Muted #1".into(),
            },
            RemoteReply::Sections(vec!["Later".into()]),
            RemoteReply::Rejected("no".into()),
            RemoteReply::View(CurrentView::PrList {
                selected_pr: Some(4),
            }),
            RemoteReply::View(CurrentView::PrList { selected_pr: None }),
            RemoteReply::View(CurrentView::Review(ReviewView {
                pr: 4,
                url: "https://github.com/owner/repo/pull/4".into(),
                base_sha: Some("b".into()),
                head_sha: None,
                commits: ReviewedCommits::SinceLastReview { sha: "c".into() },
                diff_loading: false,
                panel: ReviewPanel::Diff,
                file: Some("src/a.rs".into()),
                cursor: Some(DiffCursor {
                    line: 12,
                    start_line: Some(10),
                    side: DiffSide::Old,
                }),
            })),
            RemoteReply::Files(PrFiles {
                pr: 4,
                moved_code: MovedCodeStatus::Running,
                files: vec![PrFile {
                    path: "Cargo.lock".into(),
                    previous_path: None,
                    status: "modified".into(),
                    added: 1,
                    removed: 1,
                    truncated: false,
                    viewed: false,
                    generated: false,
                    category: "other".into(),
                    moved_lines: 0,
                    signal_lines: Some(2),
                    renamed_lines: 0,
                    moved_blocks: vec![MovedBlockSummary {
                        partner_path: "b.rs".into(),
                        partner_start_line: 1,
                        partner_end_line: 3,
                        lines: 3,
                        similarity_percent: 100,
                    }],
                    lockfile: Some(LockfileChanges {
                        updated: vec![PackageChange {
                            name: "serde".into(),
                            from: Some("1".into()),
                            to: Some("2".into()),
                        }],
                        added: vec![],
                        removed: vec![],
                    }),
                }],
            }),
            RemoteReply::PullRequests(PrList {
                fetched_at: Some(1_700_000_000),
                refreshing: true,
                status: serde_json::from_value(json!({
                    "schema": 1,
                    "repository": "owner/repo",
                    "scope": "involved",
                    "pull_requests": [
                        {"number": 1, "title": "T", "url": "u", "author": "a", "branch": "b",
                         "draft": false, "readiness": "r", "unresolved_threads": null,
                         "unseen_changes": [], "muted": false, "agent": null, "section": null},
                        {"number": 2, "title": "T", "url": "u", "author": "a", "branch": "b",
                         "draft": true, "readiness": "r", "unresolved_threads": 2,
                         "unseen_changes": ["comments"], "muted": true, "agent": "blocked",
                         "section": "Later"},
                    ],
                }))
                .unwrap(),
            }),
            RemoteReply::PullRequests(PrList {
                fetched_at: None,
                refreshing: false,
                status: serde_json::from_value(json!({
                    "schema": 1, "repository": "owner/repo", "scope": "mine", "pull_requests": [],
                }))
                .unwrap(),
            }),
        ] {
            let line = serde_json::to_string(&reply).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::from_str::<RemoteReply>(&line).unwrap(), reply);
        }
    }

    #[test]
    fn review_threads_use_snake_case_names_on_the_wire() {
        let reply = RemoteReply::Threads(ReviewThreads {
            pr: 4,
            threads: vec![ReviewThread {
                path: "src/a.rs".into(),
                line: Some(3),
                original_line: Some(2),
                side: Some(DiffSide::Old),
                resolved: true,
                outdated: false,
                comments: vec![ThreadComment {
                    id: 7,
                    author: "octo".into(),
                    body: "why?".into(),
                    created_at: "2026-01-01T00:00:00Z".into(),
                }],
            }],
            conversation: vec![
                ConversationEntry::Comment {
                    author: "a".into(),
                    body: "b".into(),
                    created_at: "c".into(),
                },
                ConversationEntry::Review {
                    state: "APPROVED".into(),
                    author: "a".into(),
                    body: "".into(),
                    created_at: "c".into(),
                },
            ],
            pending_review: vec![PendingDraft {
                draft_id: 2,
                path: "src/a.rs".into(),
                line: Some(5),
                start_line: Some(4),
                side: Some(DiffSide::New),
                in_reply_to: None,
                body: "nit".into(),
                agent_drafted: true,
            }],
        });
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            json!({"threads": {
                "pr": 4,
                "threads": [{
                    "path": "src/a.rs", "line": 3, "original_line": 2, "side": "old", "resolved": true, "outdated": false,
                    "comments": [{"id": 7, "author": "octo", "body": "why?", "created_at": "2026-01-01T00:00:00Z"}],
                }],
                "conversation": [
                    {"kind": "comment", "author": "a", "body": "b", "created_at": "c"},
                    {"kind": "review", "state": "APPROVED", "author": "a", "body": "", "created_at": "c"},
                ],
                "pending_review": [{
                    "draft_id": 2, "path": "src/a.rs", "line": 5, "start_line": 4, "side": "new",
                    "in_reply_to": null, "body": "nit", "agent_drafted": true,
                }],
            }})
        );
        let line = serde_json::to_string(&reply).unwrap();
        assert_eq!(serde_json::from_str::<RemoteReply>(&line).unwrap(), reply);
    }

    #[test]
    fn pr_agent_uses_snake_case_names_on_the_wire() {
        let reply = RemoteReply::Agent(PrAgent {
            pr: 4,
            session: "rui-agent-owner/repo-4".into(),
            state: PrAgentState::Starting,
            instruction: InstructionDelivery::FirstPrompt,
        });
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            json!({"agent": {
                "pr": 4, "session": "rui-agent-owner/repo-4", "state": "starting",
                "instruction": "first_prompt",
            }})
        );
        assert_eq!(
            serde_json::to_value(PrAgentState::Queued).unwrap(),
            json!("queued")
        );
        assert_eq!(
            serde_json::to_value(InstructionDelivery::NotSent).unwrap(),
            json!("not_sent")
        );
        let line = serde_json::to_string(&reply).unwrap();
        assert_eq!(serde_json::from_str::<RemoteReply>(&line).unwrap(), reply);
    }

    #[test]
    fn current_view_uses_tagged_snake_case_names_on_the_wire() {
        let view = RemoteReply::View(CurrentView::Review(ReviewView {
            pr: 4,
            url: "u".into(),
            base_sha: None,
            head_sha: Some("h".into()),
            commits: ReviewedCommits::Commit { sha: "c".into() },
            diff_loading: true,
            panel: ReviewPanel::FileList,
            file: None,
            cursor: Some(DiffCursor {
                line: 3,
                start_line: None,
                side: DiffSide::New,
            }),
        }));
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            json!({"view": {
                "screen": "review", "pr": 4, "url": "u", "base_sha": null, "head_sha": "h",
                "commits": {"kind": "commit", "sha": "c"}, "diff_loading": true,
                "panel": "file_list", "file": null,
                "cursor": {"line": 3, "start_line": null, "side": "new"},
            }})
        );
        assert_eq!(
            serde_json::to_value(RemoteReply::View(CurrentView::PrList { selected_pr: None }))
                .unwrap(),
            json!({"view": {"screen": "pr_list", "selected_pr": null}})
        );
        assert_eq!(
            serde_json::to_value(ReviewedCommits::All).unwrap(),
            json!({"kind": "all"})
        );
    }

    #[test]
    fn control_socket_lives_next_to_the_status_snapshot() {
        let socket = control_socket_path("owner", "repo").unwrap();
        assert_eq!(socket.file_name().unwrap(), "control.sock");
        assert_eq!(
            socket.parent(),
            crate::repo_status::status_path("owner", "repo")
                .unwrap()
                .parent()
        );
    }
}
