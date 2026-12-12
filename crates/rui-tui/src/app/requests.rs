use super::*;
use rui_core::requests::PrRequest;

/// Header of the section that lists PRs agents asked the user to act on.
pub(crate) const REQUESTS_GROUP: &str = "Requests";

/// Ticks between checks of the requests file for changes from agents.
const REQUESTS_POLL_TICKS: usize = 20;

#[derive(Default)]
pub(crate) struct RequestsState {
    pub(crate) requests: Vec<PrRequest>,
    /// Off in tests and `--local`, so nothing reads the user's requests file.
    enabled: bool,
    modified: Option<std::time::SystemTime>,
    checked_at: usize,
    /// Keys already sent to the background check for merged/closed PRs.
    pruning: HashSet<(String, String, u64)>,
}

fn requests_modified() -> Option<std::time::SystemTime> {
    rui_core::requests::requests_path()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|meta| meta.modified().ok())
}

impl RequestsState {
    pub(crate) fn load() -> Self {
        Self {
            requests: rui_core::requests::load_requests(),
            enabled: true,
            modified: requests_modified(),
            ..Self::default()
        }
    }
}

impl App {
    /// Request an agent left for `pr`, when `pr` belongs to this list.
    pub fn pr_request(&self, pr: &PullRequest) -> Option<&PrRequest> {
        if self.local_mode || pr.state != crate::types::PrState::Open {
            return None;
        }
        self.requests_state
            .requests
            .iter()
            .find(|request| request.matches(&pr.owner, &pr.repo, pr.number))
    }

    /// Section a PR is listed under: requested PRs first, then the user's own sections.
    pub(crate) fn display_group_of(&self, pr: &PullRequest) -> Option<&str> {
        if self.show_pr_history {
            return None;
        }
        if self.pr_request(pr).is_some() {
            return Some(REQUESTS_GROUP);
        }
        self.pr_groups.group_of(self.pr_store_key(pr))
    }

    /// 0 for requested PRs, 1 for ungrouped ones, then one rank per section.
    pub(crate) fn display_section_rank(&self, pr: &PullRequest) -> usize {
        if self.pr_request(pr).is_some() {
            return 0;
        }
        self.pr_groups.section_rank(self.pr_store_key(pr)) + 1
    }

    /// Re-reads the requests file when another process changed it.
    pub(super) fn reload_requests_if_changed(&mut self) -> bool {
        if !self.requests_state.enabled
            || self.tick_count < self.requests_state.checked_at + REQUESTS_POLL_TICKS
        {
            return false;
        }
        self.requests_state.checked_at = self.tick_count;
        let modified = requests_modified();
        if modified == self.requests_state.modified {
            return false;
        }
        self.requests_state.modified = modified;
        self.requests_state.requests = rui_core::requests::load_requests();
        self.pr_version = self.pr_version.wrapping_add(1);
        true
    }

    pub(super) fn clear_requests_for(&mut self, indices: &[usize]) {
        let keys: Vec<(String, String, u64)> = indices
            .iter()
            .filter_map(|&index| self.pull_requests.get(index))
            .filter(|pr| self.pr_request(pr).is_some())
            .map(|pr| (pr.owner.clone(), pr.repo.clone(), pr.number))
            .collect();
        if keys.is_empty() {
            return;
        }
        let Some(path) =
            rui_core::requests::requests_path().filter(|_| self.requests_state.enabled)
        else {
            return;
        };
        let result = rui_core::requests::update_requests(&path, |requests| {
            for (owner, repo, number) in &keys {
                rui_core::requests::remove_request(requests, owner, repo, *number);
            }
        });
        match result {
            Ok(()) => {
                self.requests_state
                    .requests
                    .retain(|request| !keys.contains(&request.key()));
                self.requests_state.modified = requests_modified();
                self.pr_version = self.pr_version.wrapping_add(1);
                let message = if keys.len() == 1 {
                    "Cleared request".to_string()
                } else {
                    format!("Cleared {} requests", keys.len())
                };
                self.set_flash_message(message);
            }
            Err(error) => self.set_error_flash_message(format!("Could not clear request: {error}")),
        }
    }

    /// After a complete open-PR list arrives, requests for PRs of this list that
    /// are missing from it are checked on GitHub and dropped once merged or closed.
    pub(super) fn prune_finished_requests(&mut self) {
        if !self.requests_state.enabled
            || self.local_mode
            || self.pr_list_scope == crate::types::PrListScope::Mine
        {
            return;
        }
        let missing: Vec<(String, String, u64)> = self
            .requests_state
            .requests
            .iter()
            .filter(|request| self.repo_in_scope(&request.owner, &request.repo))
            .filter(|request| {
                !self
                    .pull_requests
                    .iter()
                    .any(|pr| request.matches(&pr.owner, &pr.repo, pr.number))
            })
            .map(PrRequest::key)
            .filter(|key| !self.requests_state.pruning.contains(key))
            .collect();
        if missing.is_empty() {
            return;
        }
        self.requests_state.pruning.extend(missing.iter().cloned());
        std::thread::spawn(move || {
            let finished: Vec<(String, String, u64)> = missing
                .into_iter()
                .filter(|(owner, repo, number)| {
                    github::client::fetch_single_pr(owner, repo, *number)
                        .is_ok_and(|pr| pr.state != crate::types::PrState::Open)
                })
                .collect();
            if finished.is_empty() {
                return;
            }
            if let Some(path) = rui_core::requests::requests_path() {
                let _ = rui_core::requests::update_requests(&path, |requests| {
                    for (owner, repo, number) in &finished {
                        rui_core::requests::remove_request(requests, owner, repo, *number);
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_for(pr: &PullRequest) -> PrRequest {
        PrRequest {
            owner: pr.owner.clone(),
            repo: pr.repo.clone(),
            number: pr.number,
            kind: "merge".into(),
            from: "commander".into(),
            note: "merge after staging".into(),
            requested_at: "2026-12-13T00:00:00Z".into(),
        }
    }

    fn app() -> App {
        App::new_test(LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        })
    }

    #[test]
    fn requested_prs_rank_above_ungrouped_and_sectioned_prs() {
        let mut app = app();
        let requested = PullRequest::for_test("owner", "repo", 2);
        let plain = PullRequest::for_test("owner", "repo", 1);
        let sectioned = PullRequest::for_test("owner", "repo", 3);
        app.pr_groups.assign(3, Some("Later")).unwrap();
        app.requests_state.requests = vec![request_for(&requested)];

        assert_eq!(app.display_section_rank(&requested), 0);
        assert_eq!(app.display_section_rank(&plain), 1);
        assert_eq!(app.display_section_rank(&sectioned), 2);
        assert_eq!(app.display_group_of(&requested), Some(REQUESTS_GROUP));
        assert_eq!(app.display_group_of(&plain), None);
        assert_eq!(app.display_group_of(&sectioned), Some("Later"));
    }

    #[test]
    fn requests_for_closed_prs_or_other_repositories_are_not_shown() {
        let mut app = app();
        let mut pr = PullRequest::for_test("owner", "repo", 5);
        let mut other_repo = request_for(&pr);
        other_repo.repo = "other".into();
        app.requests_state.requests = vec![other_repo];
        assert!(app.pr_request(&pr).is_none());

        app.requests_state.requests = vec![request_for(&pr)];
        assert!(app.pr_request(&pr).is_some());
        pr.state = crate::types::PrState::Merged;
        assert!(app.pr_request(&pr).is_none());
    }

    #[test]
    fn clear_request_is_offered_in_the_actions_menu_for_requested_prs() {
        let mut app = app();
        app.pull_requests = vec![
            PullRequest::for_test("owner", "repo", 1),
            PullRequest::for_test("owner", "repo", 2),
        ];
        app.loading = false;
        app.requests_state.requests = vec![request_for(&app.pull_requests[0])];
        app.selected_index = 0;
        assert!(app.available_list_actions().contains(&"Clear request"));
        app.selected_index = 1;
        assert!(!app.available_list_actions().contains(&"Clear request"));
    }
}
