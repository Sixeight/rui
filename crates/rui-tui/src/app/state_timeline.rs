use super::*;

impl App {
    pub(super) fn build_timeline(&mut self) {
        self.timeline = rui_core::timeline::build_timeline(
            &self.pr_comments,
            &self.diff_comments,
            &self.pr_commits,
        );
    }
}
