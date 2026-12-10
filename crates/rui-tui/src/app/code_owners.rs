use super::*;
use rui_core::codeowners::OwnerGroup;

pub(super) struct CodeOwnerStatus {
    pub(super) key: run_tasks::PullRequestKey,
    pub(super) comment_etag: Option<String>,
    pub(super) groups: Option<Vec<OwnerGroup>>,
}

pub(super) struct CodeOwnerRequest {
    pub(super) key: run_tasks::PullRequestKey,
    pub(super) comment_etag: Option<String>,
    pub(super) base_ref_name: String,
    pub(super) paths: Vec<String>,
}

pub(super) type CodeOwnersTask = (
    JoinHandle<Result<Option<Vec<OwnerGroup>>>>,
    run_tasks::PullRequestKey,
    Option<String>,
);

impl App {
    pub(super) fn schedule_code_owner_refresh(&mut self, bg_tasks: &mut run_tasks::BgTasks) {
        if bg_tasks.code_owners.is_some() {
            return;
        }
        let Some(request) = self.code_owner_request() else {
            return;
        };
        let (owner, repo, number) = request.key.clone();
        let CodeOwnerRequest {
            key,
            comment_etag,
            base_ref_name,
            paths,
        } = request;
        bg_tasks.code_owners = Some((
            crate::telemetry::spawn_blocking_result("fetch_code_owners", move || {
                github::client::fetch_code_owner_groups(
                    &owner,
                    &repo,
                    number,
                    &base_ref_name,
                    &paths,
                )
            }),
            key,
            comment_etag,
        ));
    }

    pub(super) async fn drain_code_owner_task(
        &mut self,
        bg_tasks: &mut run_tasks::BgTasks,
    ) -> bool {
        if !bg_tasks
            .code_owners
            .as_ref()
            .is_some_and(|(handle, ..)| handle.is_finished())
        {
            return false;
        }
        let Some((handle, key, comment_etag)) = bg_tasks.code_owners.take() else {
            return false;
        };
        let groups = match handle.await {
            Ok(Ok(groups)) => groups,
            Ok(Err(error)) => {
                tracing::warn!(error = %error, "code_owners_fetch_failed");
                None
            }
            Err(error) => {
                crate::telemetry::record_join_error("fetch_code_owners", &error);
                None
            }
        };
        self.code_owner_status = Some(CodeOwnerStatus {
            key,
            comment_etag,
            groups,
        });
        true
    }

    fn reviewed_pr(&self) -> Option<&PullRequest> {
        let Screen::Review(index) = self.screen else {
            return None;
        };
        self.pull_requests.get(index)
    }

    pub fn code_owner_groups(&self) -> Option<&[OwnerGroup]> {
        let pr = self.reviewed_pr()?;
        let status = self.code_owner_status.as_ref()?;
        if status.key != (pr.owner.clone(), pr.repo.clone(), pr.number) {
            return None;
        }
        status.groups.as_deref()
    }

    pub(super) fn code_owner_request(&self) -> Option<CodeOwnerRequest> {
        if self.local_mode || self.diff_loading || self.diff_files.is_empty() {
            return None;
        }
        let pr = self.reviewed_pr()?;
        if !pr.requires_code_owner_reviews || pr.base_ref_name.is_empty() {
            return None;
        }
        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        if self
            .code_owner_status
            .as_ref()
            .is_some_and(|status| status.key == key && status.comment_etag == self.comment_etag)
        {
            return None;
        }
        Some(CodeOwnerRequest {
            key,
            comment_etag: self.comment_etag.clone(),
            base_ref_name: pr.base_ref_name.clone(),
            paths: self
                .diff_files
                .iter()
                .map(|file| file.path.clone())
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review_app() -> App {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/missing/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.local_mode = false;
        let mut pr = PullRequest::for_test("owner", "repo", 1);
        pr.requires_code_owner_reviews = true;
        pr.base_ref_name = "main".to_string();
        app.pull_requests = vec![pr, PullRequest::for_test("owner", "repo", 2)];
        app.screen = Screen::Review(0);
        app.diff_loading = false;
        app.diff_files = vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1 +1 @@\n-old\n+new",
            "modified",
        )];
        app.comment_etag = Some("etag-1".to_string());
        app
    }

    fn status(number: u64, etag: &str) -> CodeOwnerStatus {
        CodeOwnerStatus {
            key: ("owner".to_string(), "repo".to_string(), number),
            comment_etag: Some(etag.to_string()),
            groups: Some(vec![OwnerGroup {
                owners: vec!["org/backend".to_string()],
                approved: false,
            }]),
        }
    }

    #[test]
    fn requests_owners_for_the_reviewed_pr_once_its_diff_is_loaded() {
        let request = review_app().code_owner_request().expect("request");
        assert_eq!(request.key, ("owner".to_string(), "repo".to_string(), 1));
        assert_eq!(request.base_ref_name, "main");
        assert_eq!(request.paths, vec!["src/lib.rs".to_string()]);
    }

    #[test]
    fn skips_the_request_when_owners_are_not_required_or_unavailable() {
        let mut app = review_app();
        app.pull_requests[0].requires_code_owner_reviews = false;
        assert!(app.code_owner_request().is_none());

        let mut app = review_app();
        app.local_mode = true;
        assert!(app.code_owner_request().is_none());

        let mut app = review_app();
        app.diff_loading = true;
        assert!(app.code_owner_request().is_none());
    }

    #[test]
    fn refetches_only_after_the_comment_etag_changes() {
        let mut app = review_app();
        app.code_owner_status = Some(status(1, "etag-1"));
        assert!(app.code_owner_request().is_none());

        app.comment_etag = Some("etag-2".to_string());
        assert!(app.code_owner_request().is_some());
    }

    #[test]
    fn owner_groups_belong_to_the_reviewed_pr_only() {
        let mut app = review_app();
        app.code_owner_status = Some(status(1, "etag-1"));
        assert_eq!(app.code_owner_groups().map(|groups| groups.len()), Some(1));

        app.screen = Screen::Review(1);
        assert_eq!(app.code_owner_groups(), None);
    }
}
