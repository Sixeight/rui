use std::collections::{BTreeSet, HashMap};

use crate::moved::MovedCodeMap;
use crate::pipeline::types::AnnotatedDiff;
use crate::pipeline::types::AnnotatedLineKind;
use crate::types::parse_hunk_header;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffCluster {
    pub start_hunk_idx: usize,
    pub end_hunk_idx: usize,
    pub summary: String,
}

#[derive(Debug, Clone)]
struct HunkFeature {
    hunk_idx: usize,
    breadcrumb: Option<String>,
    old_start: Option<u64>,
    new_start: Option<u64>,
    substitutions: BTreeSet<(String, String)>,
    moved_partner_files: BTreeSet<usize>,
    has_moved: bool,
}

#[derive(Debug, Clone)]
struct ClusterAccumulator {
    start_hunk_idx: usize,
    end_hunk_idx: usize,
    primary_breadcrumb: Option<String>,
    last_old_start: Option<u64>,
    last_new_start: Option<u64>,
    substitutions: BTreeSet<(String, String)>,
    moved_partner_files: BTreeSet<usize>,
    has_moved: bool,
}

/// Build navigable logical-change clusters for a file.
///
/// Single-hunk clusters with no move/rename signal are omitted — those already
/// have hunk headers/breadcrumbs and would only add noise.
///
/// `file_paths` is used to label cross-file moved partners in the summary.
pub fn build_diff_clusters_with_paths(
    annotated: &AnnotatedDiff,
    hunk_breadcrumbs: &[Option<String>],
    moved_code: &MovedCodeMap,
    file_index: usize,
    file_paths: &[String],
) -> Vec<DiffCluster> {
    let hunk_features = collect_hunk_features(annotated, hunk_breadcrumbs, moved_code, file_index);
    if hunk_features.is_empty() {
        return Vec::new();
    }

    let mut clusters = Vec::new();
    let mut current = ClusterAccumulator::from_feature(&hunk_features[0]);

    for feature in hunk_features.iter().skip(1) {
        if current.relates_to(feature) {
            current.extend(feature);
        } else {
            if let Some(cluster) = current.finish(file_paths) {
                clusters.push(cluster);
            }
            current = ClusterAccumulator::from_feature(feature);
        }
    }

    if let Some(cluster) = current.finish(file_paths) {
        clusters.push(cluster);
    }
    clusters
}

fn collect_hunk_features(
    annotated: &AnnotatedDiff,
    hunk_breadcrumbs: &[Option<String>],
    moved_code: &MovedCodeMap,
    file_index: usize,
) -> Vec<HunkFeature> {
    let mut features = Vec::new();
    let mut current_hunk_idx = None;
    let mut block_to_hunk = HashMap::new();
    let mut block_idx = 0usize;

    for line in &annotated.lines {
        if block_idx < annotated.paired_blocks.len()
            && annotated.paired_blocks[block_idx].start == line.diff_idx
        {
            if let Some(hunk_idx) = current_hunk_idx {
                block_to_hunk.insert(block_idx, hunk_idx);
            }
            block_idx += 1;
        }

        if line.kind == AnnotatedLineKind::HunkHeader {
            let hunk_idx = features.len();
            let (old_start, new_start) = parse_hunk_header(&line.content).unwrap_or((0, 0));
            features.push(HunkFeature {
                hunk_idx,
                breadcrumb: hunk_breadcrumbs.get(hunk_idx).cloned().flatten(),
                old_start: (old_start != 0).then_some(old_start),
                new_start: (new_start != 0).then_some(new_start),
                substitutions: BTreeSet::new(),
                moved_partner_files: BTreeSet::new(),
                has_moved: false,
            });
            current_hunk_idx = Some(hunk_idx);
            continue;
        }

        let Some(hunk_idx) = current_hunk_idx else {
            continue;
        };

        if line.is_moved {
            features[hunk_idx].has_moved = true;
            if let Some(partner) = moved_code.partner(file_index, line.diff_idx) {
                features[hunk_idx]
                    .moved_partner_files
                    .insert(partner.partner_file_index);
            }
        }
    }

    for substitution in &annotated.substitutions {
        if let Some(&hunk_idx) = block_to_hunk.get(&substitution.block_index) {
            for pair in &substitution.pairs {
                features[hunk_idx].substitutions.insert(pair.clone());
            }
        }
    }

    features
}

impl ClusterAccumulator {
    fn from_feature(feature: &HunkFeature) -> Self {
        Self {
            start_hunk_idx: feature.hunk_idx,
            end_hunk_idx: feature.hunk_idx,
            primary_breadcrumb: feature.breadcrumb.clone(),
            last_old_start: feature.old_start,
            last_new_start: feature.new_start,
            substitutions: feature.substitutions.clone(),
            moved_partner_files: feature.moved_partner_files.clone(),
            has_moved: feature.has_moved,
        }
    }

    fn relates_to(&self, feature: &HunkFeature) -> bool {
        if self.end_hunk_idx + 1 != feature.hunk_idx {
            return false;
        }

        let same_substitution = !feature.substitutions.is_empty()
            && feature
                .substitutions
                .iter()
                .any(|pair| self.substitutions.contains(pair));

        let same_moved_target = self.has_moved
            && feature.has_moved
            && !feature.moved_partner_files.is_empty()
            && feature
                .moved_partner_files
                .iter()
                .any(|partner| self.moved_partner_files.contains(partner));

        let same_breadcrumb = match (
            self.primary_breadcrumb.as_deref(),
            feature.breadcrumb.as_deref(),
        ) {
            (Some(current), Some(next)) if current == next => {
                close_enough(self.last_new_start, feature.new_start)
                    || close_enough(self.last_old_start, feature.old_start)
            }
            _ => false,
        };

        same_substitution || same_moved_target || same_breadcrumb
    }

    fn extend(&mut self, feature: &HunkFeature) {
        self.end_hunk_idx = feature.hunk_idx;
        self.last_old_start = feature.old_start.or(self.last_old_start);
        self.last_new_start = feature.new_start.or(self.last_new_start);
        self.substitutions
            .extend(feature.substitutions.iter().cloned());
        self.moved_partner_files
            .extend(feature.moved_partner_files.iter().copied());
        self.has_moved |= feature.has_moved;
        if self.primary_breadcrumb.is_none() {
            self.primary_breadcrumb = feature.breadcrumb.clone();
        }
    }

    fn is_significant(&self) -> bool {
        let multi_hunk = self.end_hunk_idx > self.start_hunk_idx;
        multi_hunk || self.has_moved || !self.substitutions.is_empty()
    }

    fn finish(self, file_paths: &[String]) -> Option<DiffCluster> {
        if !self.is_significant() {
            return None;
        }

        let hunk_count = self.end_hunk_idx - self.start_hunk_idx + 1;
        let partner_label = self.moved_partner_label(file_paths);
        let summary = if let Some((old, new)) = self.substitutions.iter().next() {
            let extra = if self.substitutions.len() > 1 {
                format!(" +{}", self.substitutions.len() - 1)
            } else {
                String::new()
            };
            format!(" {} → {}{} ({})", old, new, extra, hunk_label(hunk_count))
        } else if self.has_moved {
            match partner_label {
                Some(partner) => format!(" moved ↔ {} ({})", partner, hunk_label(hunk_count)),
                None => format!(" moved code ({})", hunk_label(hunk_count)),
            }
        } else if let Some(breadcrumb) = self.primary_breadcrumb.as_deref() {
            format!(" {} ({})", breadcrumb, hunk_label(hunk_count))
        } else {
            format!(" related changes ({})", hunk_label(hunk_count))
        };

        Some(DiffCluster {
            start_hunk_idx: self.start_hunk_idx,
            end_hunk_idx: self.end_hunk_idx,
            summary,
        })
    }

    fn moved_partner_label(&self, file_paths: &[String]) -> Option<String> {
        if self.moved_partner_files.is_empty() {
            return None;
        }
        let mut names: Vec<&str> = self
            .moved_partner_files
            .iter()
            .filter_map(|&idx| file_paths.get(idx).map(|p| path_basename(p)))
            .collect();
        if names.is_empty() {
            return None;
        }
        names.sort_unstable();
        names.dedup();
        Some(names.join(", "))
    }
}

fn path_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn close_enough(current: Option<u64>, next: Option<u64>) -> bool {
    match (current, next) {
        (Some(current), Some(next)) => current.abs_diff(next) <= 80,
        _ => true,
    }
}

fn hunk_label(hunk_count: usize) -> String {
    match hunk_count {
        1 => "1 hunk".to_string(),
        count => format!("{count} hunks"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moved::detect_moved_code;
    use crate::pipeline::annotate::annotate_diff;
    use crate::types::{CommentThread, DiffFile, DiffHunk, DiffLine, PendingReviewComment};

    fn annotate(
        hunks: &[DiffHunk],
        moved_code: &MovedCodeMap,
        file_index: usize,
        file_path: &str,
    ) -> AnnotatedDiff {
        annotate_diff(
            hunks,
            moved_code,
            file_index,
            &Vec::<CommentThread>::new(),
            &Vec::<PendingReviewComment>::new(),
            file_path,
            false,
            None,
        )
    }

    fn hunk(header: &str, lines: Vec<DiffLine>) -> DiffHunk {
        DiffHunk {
            header: header.to_string(),
            lines,
        }
    }

    #[test]
    fn build_diff_clusters_groups_near_hunks_with_same_breadcrumb() {
        let hunks = vec![
            hunk(
                "@@ -10,2 +10,2 @@",
                vec![
                    DiffLine::Removed("let x = compute_a();".to_string()),
                    DiffLine::Added("let x = compute_a_v2();".to_string()),
                ],
            ),
            hunk(
                "@@ -24,2 +24,2 @@",
                vec![
                    DiffLine::Removed("let y = compute_b();".to_string()),
                    DiffLine::Added("let y = compute_b_v2();".to_string()),
                ],
            ),
        ];

        let annotated = annotate(&hunks, &MovedCodeMap::empty(), 0, "src/lib.rs");

        let clusters = build_diff_clusters_with_paths(
            &annotated,
            &[Some("fn parse".to_string()), Some("fn parse".to_string())],
            &MovedCodeMap::empty(),
            0,
            &[],
        );

        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].start_hunk_idx, 0);
        assert_eq!(clusters[0].end_hunk_idx, 1);
        assert!(clusters[0].summary.contains("fn parse"));
        assert!(clusters[0].summary.contains("2 hunks"));
        assert!(!clusters[0].summary.contains("Cluster"));
    }

    #[test]
    fn build_diff_clusters_splits_unrelated_hunks() {
        let hunks = vec![
            hunk(
                "@@ -10,1 +10,1 @@",
                vec![
                    DiffLine::Removed("old_alpha();".to_string()),
                    DiffLine::Added("new_alpha();".to_string()),
                ],
            ),
            hunk(
                "@@ -200,1 +200,1 @@",
                vec![
                    DiffLine::Removed("old_beta();".to_string()),
                    DiffLine::Added("new_beta();".to_string()),
                ],
            ),
        ];

        let annotated = annotate(&hunks, &MovedCodeMap::empty(), 0, "src/lib.rs");

        let clusters = build_diff_clusters_with_paths(
            &annotated,
            &[Some("fn alpha".to_string()), Some("fn beta".to_string())],
            &MovedCodeMap::empty(),
            0,
            &[],
        );

        // Two unrelated single-hunk changes are not significant clusters.
        assert!(clusters.is_empty());
    }

    #[test]
    fn build_diff_clusters_groups_hunks_with_same_substitution() {
        let hunks = vec![
            hunk(
                "@@ -10,2 +10,2 @@",
                vec![
                    DiffLine::Removed("let old_name = foo(old_name);".to_string()),
                    DiffLine::Removed("println!(old_name);".to_string()),
                    DiffLine::Added("let new_name = foo(new_name);".to_string()),
                    DiffLine::Added("println!(new_name);".to_string()),
                ],
            ),
            hunk(
                "@@ -40,2 +40,2 @@",
                vec![
                    DiffLine::Removed("return old_name + old_name;".to_string()),
                    DiffLine::Removed("trace!(old_name);".to_string()),
                    DiffLine::Added("return new_name + new_name;".to_string()),
                    DiffLine::Added("trace!(new_name);".to_string()),
                ],
            ),
        ];

        let annotated = annotate(&hunks, &MovedCodeMap::empty(), 0, "src/lib.rs");

        let clusters = build_diff_clusters_with_paths(
            &annotated,
            &[None, None],
            &MovedCodeMap::empty(),
            0,
            &[],
        );

        assert_eq!(clusters.len(), 1);
        assert!(clusters[0].summary.contains("old_name"));
        assert!(clusters[0].summary.contains("new_name"));
    }

    #[test]
    fn build_diff_clusters_groups_hunks_with_same_moved_target_file() {
        let file_a = DiffFile::from_patch(
            "src/from.rs",
            "@@ -1,3 +1,0 @@\n-alpha_line_1\n-alpha_line_2\n-alpha_line_3\n@@ -20,3 +17,0 @@\n-beta_line_1\n-beta_line_2\n-beta_line_3",
            "modified",
        );
        let file_b = DiffFile::from_patch(
            "src/to.rs",
            "@@ -1,0 +1,3 @@\n+alpha_line_1\n+alpha_line_2\n+alpha_line_3\n@@ -10,0 +13,3 @@\n+beta_line_1\n+beta_line_2\n+beta_line_3",
            "modified",
        );
        let paths = vec!["src/from.rs".to_string(), "src/to.rs".to_string()];
        let moved = detect_moved_code(&[file_a.clone(), file_b], 3);
        let annotated = annotate(&file_a.hunks, &moved, 0, "src/from.rs");

        let clusters = build_diff_clusters_with_paths(&annotated, &[None, None], &moved, 0, &paths);

        assert_eq!(clusters.len(), 1);
        assert!(clusters[0].summary.contains("moved"));
        assert!(clusters[0].summary.contains("to.rs"));
    }

    #[test]
    fn build_diff_clusters_omits_single_hunk_without_signal() {
        let hunks = vec![hunk(
            "@@ -10,1 +10,1 @@",
            vec![
                DiffLine::Removed("old_alpha();".to_string()),
                DiffLine::Added("new_alpha();".to_string()),
            ],
        )];

        let annotated = annotate(&hunks, &MovedCodeMap::empty(), 0, "src/lib.rs");
        let clusters = build_diff_clusters_with_paths(
            &annotated,
            &[Some("fn alpha".to_string())],
            &MovedCodeMap::empty(),
            0,
            &[],
        );

        assert!(clusters.is_empty());
    }

    #[test]
    fn build_diff_clusters_keeps_single_hunk_with_substitution() {
        let hunks = vec![hunk(
            "@@ -10,2 +10,2 @@",
            vec![
                DiffLine::Removed("let old_name = foo(old_name);".to_string()),
                DiffLine::Removed("println!(old_name);".to_string()),
                DiffLine::Added("let new_name = foo(new_name);".to_string()),
                DiffLine::Added("println!(new_name);".to_string()),
            ],
        )];

        let annotated = annotate(&hunks, &MovedCodeMap::empty(), 0, "src/lib.rs");
        let clusters =
            build_diff_clusters_with_paths(&annotated, &[None], &MovedCodeMap::empty(), 0, &[]);

        assert_eq!(clusters.len(), 1);
        assert!(clusters[0].summary.contains("old_name"));
        assert!(clusters[0].summary.contains("new_name"));
    }
}
