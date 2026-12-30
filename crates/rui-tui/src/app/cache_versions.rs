/// Monotonic version counters driving render and derived-view cache invalidation.
///
/// Keeping all five counters in one type makes invalidation intent explicit and
/// guarantees consistent wrapping increments across the app.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CacheVersions {
    prs: usize,
    files: usize,
    collapsed: usize,
    comments: usize,
    ci: usize,
}

impl CacheVersions {
    pub(crate) fn prs(&self) -> usize {
        self.prs
    }

    pub(crate) fn files(&self) -> usize {
        self.files
    }

    pub(crate) fn collapsed(&self) -> usize {
        self.collapsed
    }

    pub(crate) fn comments(&self) -> usize {
        self.comments
    }

    pub(crate) fn ci(&self) -> usize {
        self.ci
    }

    pub(crate) fn bump_prs(&mut self) {
        self.prs = self.prs.wrapping_add(1);
    }

    pub(crate) fn bump_files(&mut self) {
        self.files = self.files.wrapping_add(1);
    }

    pub(crate) fn bump_collapsed(&mut self) {
        self.collapsed = self.collapsed.wrapping_add(1);
    }

    pub(crate) fn bump_comments(&mut self) {
        self.comments = self.comments.wrapping_add(1);
    }

    pub(crate) fn bump_ci(&mut self) {
        self.ci = self.ci.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::CacheVersions;

    #[test]
    fn bumping_one_counter_leaves_the_others_unchanged() {
        let mut versions = CacheVersions::default();
        versions.bump_prs();
        assert_eq!(versions.prs(), 1);
        assert_eq!(versions.files(), 0);
        assert_eq!(versions.collapsed(), 0);
        assert_eq!(versions.comments(), 0);
        assert_eq!(versions.ci(), 0);

        versions.bump_files();
        versions.bump_collapsed();
        versions.bump_comments();
        versions.bump_ci();
        assert_eq!(versions.files(), 1);
        assert_eq!(versions.collapsed(), 1);
        assert_eq!(versions.comments(), 1);
        assert_eq!(versions.ci(), 1);
    }

    #[test]
    fn bumps_wrap_without_panicking() {
        let mut versions = CacheVersions {
            prs: usize::MAX,
            files: usize::MAX,
            collapsed: usize::MAX,
            comments: usize::MAX,
            ci: usize::MAX,
        };
        versions.bump_prs();
        versions.bump_files();
        versions.bump_collapsed();
        versions.bump_comments();
        versions.bump_ci();
        assert_eq!(versions, CacheVersions::default());
    }
}
