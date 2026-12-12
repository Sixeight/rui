/// Repository name that stands for every repository of an owner.
///
/// GitHub repository names only contain `[A-Za-z0-9._-]`, so `@org` never
/// collides with a real repository.
pub const ORG_WIDE_REPO: &str = "@org";

pub fn is_org_wide(repo: &str) -> bool {
    repo == ORG_WIDE_REPO
}

/// Whether a PR in `pr_owner/pr_repo` belongs to the list scoped to `owner/repo`.
pub fn repo_in_scope(owner: &str, repo: &str, pr_owner: &str, pr_repo: &str) -> bool {
    pr_owner == owner && (is_org_wide(repo) || pr_repo == repo)
}

/// Key used to persist per-PR local state (mutes, sections) for a list scope.
///
/// Single-repository lists keep using the PR number so existing state files stay
/// valid. Org-wide lists fold the repository name into the upper 32 bits.
pub fn pr_store_key(scope_repo: &str, pr_repo: &str, number: u64) -> u64 {
    if !is_org_wide(scope_repo) {
        return number;
    }
    let mut hash: u32 = 0x811c_9dc5;
    for byte in pr_repo.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    (u64::from(hash) << 32) | (number & 0xffff_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_in_scope_matches_every_repo_of_the_owner_for_org_wide_lists() {
        assert!(repo_in_scope("acme", ORG_WIDE_REPO, "acme", "api"));
        assert!(repo_in_scope("acme", ORG_WIDE_REPO, "acme", "web"));
        assert!(!repo_in_scope("acme", ORG_WIDE_REPO, "other", "api"));
        assert!(repo_in_scope("acme", "api", "acme", "api"));
        assert!(!repo_in_scope("acme", "api", "acme", "web"));
    }

    #[test]
    fn pr_store_key_keeps_numbers_for_single_repo_lists() {
        assert_eq!(pr_store_key("api", "api", 42), 42);
    }

    #[test]
    fn pr_store_key_separates_same_numbers_across_repos_in_org_wide_lists() {
        let api = pr_store_key(ORG_WIDE_REPO, "api", 42);
        let web = pr_store_key(ORG_WIDE_REPO, "web", 42);
        assert_ne!(api, web);
        assert_eq!(api, pr_store_key(ORG_WIDE_REPO, "api", 42));
        assert_eq!(api & 0xffff_ffff, 42);
    }
}
