#[derive(Debug, Clone, PartialEq)]
pub struct PrCommit {
    pub sha: String,
    pub short_sha: String,
    pub message_headline: String,
    pub author: String,
    pub committed_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommitRange {
    All,
    Uncommitted,
    Single(usize),
    SinceLastReview(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommentTarget {
    None,
    PrLevel,
    File {
        path: String,
    },
    Line {
        path: String,
        line: u64,
        side: String,
        start_line: Option<u64>,
        start_side: Option<String>,
    },
    Reply {
        comment_id: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffFilter {
    All,
    Impl,
    Tests,
}

impl DiffFilter {
    pub fn label(self) -> &'static str {
        match self {
            DiffFilter::All => "all",
            DiffFilter::Impl => "impl",
            DiffFilter::Tests => "tests",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CiState {
    Passed,
    Failed,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiFilter(pub std::collections::BTreeSet<CiState>);

impl CiFilter {
    pub fn all() -> Self {
        Self(std::collections::BTreeSet::new())
    }

    pub fn single(state: CiState) -> Self {
        let mut set = std::collections::BTreeSet::new();
        set.insert(state);
        Self(set)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn from_states(states: &[CiState]) -> Self {
        Self(states.iter().copied().collect())
    }

    pub fn is_all(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, state: CiState) -> bool {
        self.0.contains(&state)
    }

    pub fn matches(&self, checks: crate::types::ChecksState) -> bool {
        if self.is_all() {
            return true;
        }
        match checks {
            crate::types::ChecksState::Success => self.0.contains(&CiState::Passed),
            crate::types::ChecksState::Failure => self.0.contains(&CiState::Failed),
            crate::types::ChecksState::Pending | crate::types::ChecksState::Unknown => {
                self.0.contains(&CiState::Pending)
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn next(&self) -> Self {
        use CiState::*;
        if self.is_all() {
            Self::single(Passed)
        } else if self.0 == std::collections::BTreeSet::from([Passed]) {
            Self::single(Failed)
        } else if self.0 == std::collections::BTreeSet::from([Failed]) {
            Self::single(Pending)
        } else if self.0 == std::collections::BTreeSet::from([Pending]) {
            Self::from_states(&[Passed, Pending])
        } else {
            Self::all()
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn label(&self) -> String {
        if self.is_all() {
            return "all".to_string();
        }
        let mut parts = Vec::new();
        if self.0.contains(&CiState::Passed) {
            parts.push("passed");
        }
        if self.0.contains(&CiState::Failed) {
            parts.push("failed");
        }
        if self.0.contains(&CiState::Pending) {
            parts.push("pending");
        }
        parts.join("+")
    }
}

impl<'de> serde::Deserialize<'de> for CiFilter {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum CiFilterRepr {
            Single(String),
            Multiple(Vec<String>),
        }

        fn parse_state<E: serde::de::Error>(s: &str) -> Result<Option<CiState>, E> {
            match s {
                "all" => Ok(None),
                "passed" => Ok(Some(CiState::Passed)),
                "failed" => Ok(Some(CiState::Failed)),
                "pending" => Ok(Some(CiState::Pending)),
                other => Err(E::unknown_variant(
                    other,
                    &["all", "passed", "failed", "pending"],
                )),
            }
        }

        let repr = CiFilterRepr::deserialize(deserializer)?;
        match repr {
            CiFilterRepr::Single(s) => match parse_state::<D::Error>(&s)? {
                None => Ok(CiFilter::all()),
                Some(state) => Ok(CiFilter::single(state)),
            },
            CiFilterRepr::Multiple(v) => {
                let mut set = std::collections::BTreeSet::new();
                for s in &v {
                    if let Some(state) = parse_state::<D::Error>(s)? {
                        set.insert(state);
                    }
                }
                Ok(CiFilter(set))
            }
        }
    }
}

impl Default for CiFilter {
    fn default() -> Self {
        Self::all()
    }
}

#[cfg(test)]
mod ci_filter_tests {
    use super::*;
    use crate::types::ChecksState;

    #[test]
    fn all_filter_matches_everything() {
        let filter = CiFilter::all();
        assert!(filter.is_all());
        assert!(filter.matches(ChecksState::Success));
        assert!(filter.matches(ChecksState::Failure));
        assert!(filter.matches(ChecksState::Pending));
        assert!(filter.matches(ChecksState::Unknown));
    }

    #[test]
    fn single_passed_filter() {
        let filter = CiFilter::single(CiState::Passed);
        assert!(!filter.is_all());
        assert!(filter.matches(ChecksState::Success));
        assert!(!filter.matches(ChecksState::Failure));
        assert!(!filter.matches(ChecksState::Pending));
    }

    #[test]
    fn single_failed_filter() {
        let filter = CiFilter::single(CiState::Failed);
        assert!(filter.matches(ChecksState::Failure));
        assert!(!filter.matches(ChecksState::Success));
        assert!(!filter.matches(ChecksState::Pending));
    }

    #[test]
    fn single_pending_filter_matches_pending_and_unknown() {
        let filter = CiFilter::single(CiState::Pending);
        assert!(filter.matches(ChecksState::Pending));
        assert!(filter.matches(ChecksState::Unknown));
        assert!(!filter.matches(ChecksState::Success));
    }

    #[test]
    fn compound_passed_pending_filter() {
        let filter = CiFilter::from_states(&[CiState::Passed, CiState::Pending]);
        assert!(filter.matches(ChecksState::Success));
        assert!(filter.matches(ChecksState::Pending));
        assert!(filter.matches(ChecksState::Unknown));
        assert!(!filter.matches(ChecksState::Failure));
    }

    #[test]
    fn next_cycle() {
        let f = CiFilter::all();
        let f = f.next();
        assert_eq!(f, CiFilter::single(CiState::Passed));
        let f = f.next();
        assert_eq!(f, CiFilter::single(CiState::Failed));
        let f = f.next();
        assert_eq!(f, CiFilter::single(CiState::Pending));
        let f = f.next();
        assert_eq!(
            f,
            CiFilter::from_states(&[CiState::Passed, CiState::Pending])
        );
        let f = f.next();
        assert_eq!(f, CiFilter::all());
    }

    #[test]
    fn label_display() {
        assert_eq!(CiFilter::all().label(), "all");
        assert_eq!(CiFilter::single(CiState::Passed).label(), "passed");
        assert_eq!(CiFilter::single(CiState::Failed).label(), "failed");
        assert_eq!(CiFilter::single(CiState::Pending).label(), "pending");
        assert_eq!(
            CiFilter::from_states(&[CiState::Passed, CiState::Pending]).label(),
            "passed+pending"
        );
    }

    #[test]
    fn deserialize_single_string() {
        let filter: CiFilter = toml::from_str::<toml::Value>("ci = \"passed\"").unwrap()["ci"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(filter, CiFilter::single(CiState::Passed));
    }

    #[test]
    fn deserialize_all_string() {
        let filter: CiFilter = toml::from_str::<toml::Value>("ci = \"all\"").unwrap()["ci"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(filter, CiFilter::all());
    }

    #[test]
    fn deserialize_array() {
        let filter: CiFilter = toml::from_str::<toml::Value>("ci = [\"passed\", \"pending\"]")
            .unwrap()["ci"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(
            filter,
            CiFilter::from_states(&[CiState::Passed, CiState::Pending])
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrOwnerKind {
    Requested,
    Mine,
    Involved,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum PrListScope {
    /// Author / assignee / review-requested / reviewed-by the current user.
    #[default]
    Involved,
    /// Every open PR in the repository.
    AllOpen,
    Mine,
}

impl PrListScope {
    pub fn covers(self, requested: Self) -> bool {
        self == requested || (self == Self::AllOpen && requested == Self::Involved)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrOwnerFilter(pub std::collections::BTreeSet<PrOwnerKind>);

impl PrOwnerFilter {
    pub fn all() -> Self {
        Self(std::collections::BTreeSet::new())
    }

    /// Non-Other categories: requested + mine + involved.
    pub fn involved() -> Self {
        Self(std::collections::BTreeSet::from([
            PrOwnerKind::Requested,
            PrOwnerKind::Mine,
            PrOwnerKind::Involved,
        ]))
    }

    pub fn single(kind: PrOwnerKind) -> Self {
        let mut set = std::collections::BTreeSet::new();
        set.insert(kind);
        Self(set)
    }

    pub fn is_all(&self) -> bool {
        self.0.is_empty()
    }

    /// Full-repo fetch is required for All or any filter that includes Other.
    pub fn requires_all_open_prs(&self) -> bool {
        self.is_all() || self.0.contains(&PrOwnerKind::Other)
    }

    pub fn list_scope(&self) -> PrListScope {
        if self.requires_all_open_prs() {
            PrListScope::AllOpen
        } else {
            PrListScope::Involved
        }
    }

    pub fn matches_pr(&self, pr: &crate::types::PullRequest) -> bool {
        if self.is_all() {
            return true;
        }
        self.0.iter().any(|kind| match kind {
            PrOwnerKind::Requested => pr.review_state == crate::types::ReviewState::Requested,
            PrOwnerKind::Mine => pr.is_author,
            PrOwnerKind::Involved => {
                pr.is_assignee || pr.review_state == crate::types::ReviewState::Reviewed
            }
            PrOwnerKind::Other => {
                !pr.is_author
                    && !pr.is_assignee
                    && pr.review_state == crate::types::ReviewState::Other
            }
        })
    }
}

impl Default for PrOwnerFilter {
    fn default() -> Self {
        Self::all()
    }
}

impl<'de> serde::Deserialize<'de> for PrOwnerFilter {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum PrOwnerFilterRepr {
            Single(String),
            Multiple(Vec<String>),
        }

        fn parse_kind<E: serde::de::Error>(s: &str) -> Result<Option<PrOwnerKind>, E> {
            match s {
                "all" => Ok(None),
                "requested" => Ok(Some(PrOwnerKind::Requested)),
                "mine" => Ok(Some(PrOwnerKind::Mine)),
                "involved" => Ok(Some(PrOwnerKind::Involved)),
                "other" => Ok(Some(PrOwnerKind::Other)),
                other => Err(E::unknown_variant(
                    other,
                    &["all", "requested", "mine", "involved", "other"],
                )),
            }
        }

        let repr = PrOwnerFilterRepr::deserialize(deserializer)?;
        match repr {
            PrOwnerFilterRepr::Single(s) => match parse_kind::<D::Error>(&s)? {
                None => Ok(PrOwnerFilter::all()),
                Some(kind) => Ok(PrOwnerFilter::single(kind)),
            },
            PrOwnerFilterRepr::Multiple(v) => {
                let mut set = std::collections::BTreeSet::new();
                for s in &v {
                    if let Some(kind) = parse_kind::<D::Error>(s)? {
                        set.insert(kind);
                    }
                }
                Ok(PrOwnerFilter(set))
            }
        }
    }
}

#[cfg(test)]
mod pr_owner_filter_tests {
    use super::{PrListScope, PrOwnerFilter, PrOwnerKind};

    #[test]
    fn involved_filter_does_not_require_all_open_prs() {
        let filter = PrOwnerFilter::involved();
        assert!(!filter.requires_all_open_prs());
        assert_eq!(filter.list_scope(), PrListScope::Involved);
        assert!(filter.0.contains(&PrOwnerKind::Requested));
        assert!(filter.0.contains(&PrOwnerKind::Mine));
        assert!(filter.0.contains(&PrOwnerKind::Involved));
        assert!(!filter.0.contains(&PrOwnerKind::Other));
    }

    #[test]
    fn all_and_other_require_all_open_prs() {
        assert!(PrOwnerFilter::all().requires_all_open_prs());
        assert_eq!(PrOwnerFilter::all().list_scope(), PrListScope::AllOpen);
        assert!(PrOwnerFilter::single(PrOwnerKind::Other).requires_all_open_prs());
        assert_eq!(
            PrOwnerFilter::single(PrOwnerKind::Other).list_scope(),
            PrListScope::AllOpen
        );
    }

    #[test]
    fn requested_only_uses_involved_scope() {
        let filter = PrOwnerFilter::single(PrOwnerKind::Requested);
        assert!(!filter.requires_all_open_prs());
        assert_eq!(filter.list_scope(), PrListScope::Involved);
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DraftFilter {
    #[default]
    All,
    Open,
    Draft,
}

impl DraftFilter {
    #[cfg(any(test, feature = "test-support"))]
    pub fn label(self) -> &'static str {
        match self {
            DraftFilter::All => "all",
            DraftFilter::Open => "open",
            DraftFilter::Draft => "draft",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AttentionFilter {
    #[default]
    All,
    Actionable,
    Ready,
    Waiting,
    Parked,
}

impl AttentionFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Actionable => "actionable",
            Self::Ready => "ready",
            Self::Waiting => "waiting",
            Self::Parked => "parked",
        }
    }

    pub fn matches(self, pr: &crate::types::PullRequest) -> bool {
        if self == Self::All {
            return true;
        }
        let flags = pr.attention_flags();
        if flags.contains(&crate::types::PrAttention::Loading) {
            return true;
        }
        match self {
            Self::All => true,
            Self::Actionable => {
                flags.contains(&crate::types::PrAttention::Respond)
                    || flags.contains(&crate::types::PrAttention::Fix)
            }
            Self::Ready => flags.contains(&crate::types::PrAttention::Ready),
            Self::Waiting => flags.contains(&crate::types::PrAttention::Waiting),
            Self::Parked => flags.contains(&crate::types::PrAttention::Parked),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReviewEvent {
    Comment,
    Approve,
    RequestChanges,
}

impl ReviewEvent {
    pub fn label(self) -> &'static str {
        match self {
            ReviewEvent::Comment => "COMMENT",
            ReviewEvent::Approve => "APPROVE",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
        }
    }

    pub fn display(self) -> &'static str {
        match self {
            ReviewEvent::Comment => "Comment",
            ReviewEvent::Approve => "Approve",
            ReviewEvent::RequestChanges => "Request Changes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MergeMethod {
    Squash,
    Merge,
    Rebase,
}

impl MergeMethod {
    pub fn display(self) -> &'static str {
        match self {
            MergeMethod::Squash => "Squash",
            MergeMethod::Merge => "Merge",
            MergeMethod::Rebase => "Rebase",
        }
    }

    pub fn api_method(self) -> &'static str {
        match self {
            MergeMethod::Squash => "squash",
            MergeMethod::Merge => "merge",
            MergeMethod::Rebase => "rebase",
        }
    }

    pub fn graphql_method(self) -> &'static str {
        match self {
            MergeMethod::Squash => "SQUASH",
            MergeMethod::Merge => "MERGE",
            MergeMethod::Rebase => "REBASE",
        }
    }
}

#[cfg(test)]
mod draft_filter_tests {
    use super::*;

    #[test]
    fn default_is_all() {
        assert_eq!(DraftFilter::default(), DraftFilter::All);
    }

    #[test]
    fn labels() {
        assert_eq!(DraftFilter::All.label(), "all");
        assert_eq!(DraftFilter::Open.label(), "open");
        assert_eq!(DraftFilter::Draft.label(), "draft");
    }

    #[test]
    fn deserialize_string() {
        let filter: DraftFilter =
            toml::from_str::<toml::Value>("draft = \"open\"").unwrap()["draft"]
                .clone()
                .try_into()
                .unwrap();
        assert_eq!(filter, DraftFilter::Open);
    }

    #[test]
    fn deserialize_all() {
        let filter: DraftFilter =
            toml::from_str::<toml::Value>("draft = \"all\"").unwrap()["draft"]
                .clone()
                .try_into()
                .unwrap();
        assert_eq!(filter, DraftFilter::All);
    }
}

/// Diff density: how aggressively quiet / low-signal lines are folded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DensityMode {
    /// Show all lines (adaptive/indent folds still apply).
    Normal,
    /// Fold trivial/low-importance change lines (peek style).
    #[default]
    Signal,
}

impl DensityMode {
    /// Toggle low-signal folding on/off.
    pub fn toggle_signal(self) -> Self {
        match self {
            DensityMode::Signal => DensityMode::Normal,
            DensityMode::Normal => DensityMode::Signal,
        }
    }
}

impl<'de> serde::Deserialize<'de> for DensityMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = <String as serde::Deserialize>::deserialize(deserializer)?;
        match s.as_str() {
            "normal" => Ok(DensityMode::Normal),
            "signal" => Ok(DensityMode::Signal),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &["normal", "signal"],
            )),
        }
    }
}
