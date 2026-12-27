use std::collections::{HashMap, HashSet};

use crate::moved::MovedCodeMap;
use crate::pipeline::substitution::PrSubstitutions;
use crate::types::{DensityMode, DiffFile, DiffLine, DiffWalkKind, walk_diff};

use super::types::{AnnotatedDiff, AnnotatedLine, AnnotatedLineKind, LineImportance};

/// Signal folds only kick in for runs of at least this many consecutive noise lines.
pub const SIGNAL_MIN_RUN: usize = 3;

/// Whether a line should be folded away under the given density mode.
///
/// Adaptive-hidden and indent-only lines are left to their existing folds.
/// Lines with discussion, CI annotations, or new-since-review stay visible.
pub fn is_density_noise(mode: DensityMode, line: &AnnotatedLine, has_discussion: bool) -> bool {
    if mode == DensityMode::Normal {
        return false;
    }
    if matches!(
        line.kind,
        AnnotatedLineKind::HunkHeader | AnnotatedLineKind::Header
    ) {
        return false;
    }
    if has_discussion || !line.ci_annotations.is_empty() {
        return false;
    }
    // Existing folds handle these.
    if line.is_adaptive_hidden || line.is_indent_only {
        return false;
    }

    match mode {
        DensityMode::Normal => false,
        DensityMode::Signal => {
            matches!(
                line.kind,
                AnnotatedLineKind::Added | AnnotatedLineKind::Removed
            ) && line.importance <= LineImportance::Low
        }
    }
}

/// Changed lines of one file, counted by why a reviewer may skip them.
///
/// Each line lands in exactly one bucket, checked in field order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileSignal {
    /// Blank lines, comments, and imports.
    pub low_signal: usize,
    pub moved: usize,
    /// Lines whose only change is a PR-wide rename.
    pub substitution: usize,
    /// Unmoved lines too short to match as moved code, such as a lone `}`.
    pub short: usize,
    pub signal: usize,
}

impl FileSignal {
    pub fn changed(&self) -> usize {
        self.low_signal + self.moved + self.substitution + self.short + self.signal
    }

    /// Every change is a blank line, comment, or import.
    pub fn is_low_signal(&self) -> bool {
        self.changed() > 0 && self.low_signal == self.changed()
    }

    /// Moved code or applied renames, with nothing else of substance changed.
    pub fn is_mechanical(&self) -> bool {
        (self.moved > 0 || self.substitution > 0) && self.signal == 0
    }

    pub fn mechanical_label(&self) -> Option<&'static str> {
        if !self.is_mechanical() {
            None
        } else if self.substitution == 0 {
            Some("moved")
        } else if self.moved == 0 {
            Some("renamed")
        } else {
            Some("moved/ren")
        }
    }
}

/// Classify a file's changed lines. Generated and truncated files report none.
pub fn file_signal(
    file: &DiffFile,
    file_index: usize,
    moved_code: &MovedCodeMap,
    pr_substitutions: &PrSubstitutions,
    ignore_whitespace: bool,
) -> FileSignal {
    let mut signal = FileSignal::default();
    if file.generated || file.truncated {
        return signal;
    }
    let moved_code = moved_code.for_whitespace_mode(ignore_whitespace);
    let hunks = crate::pipeline::preprocess::preprocess_hunks(&file.hunks, ignore_whitespace);
    let substitution_lines = pr_substitutions.substitution_lines(&file.path, &hunks);
    for item in walk_diff(&hunks) {
        let DiffWalkKind::Line(DiffLine::Added(content) | DiffLine::Removed(content)) = &item.kind
        else {
            continue;
        };
        let bucket = if crate::pipeline::annotate::is_low_importance_content(content) {
            &mut signal.low_signal
        } else if moved_code.is_moved(file_index, item.diff_idx) {
            &mut signal.moved
        } else if substitution_lines.contains(&item.diff_idx) {
            &mut signal.substitution
        } else if crate::moved::is_too_short_to_move(content) {
            &mut signal.short
        } else {
            &mut signal.signal
        };
        *bucket += 1;
    }
    signal
}

/// Map of run-start line index → run length for consecutive density-noise lines.
pub fn density_noise_runs(annotated: &AnnotatedDiff, mode: DensityMode) -> HashMap<usize, usize> {
    if mode == DensityMode::Normal {
        return HashMap::new();
    }

    let mut runs = HashMap::new();
    let mut line_idx = 0;
    while line_idx < annotated.lines.len() {
        let line = &annotated.lines[line_idx];
        let has_discussion = annotated.comment_map.contains_key(&line.diff_idx)
            || annotated.pending_map.contains_key(&line.diff_idx);
        if !is_density_noise(mode, line, has_discussion) {
            line_idx += 1;
            continue;
        }

        let start = line_idx;
        line_idx += 1;
        while line_idx < annotated.lines.len() {
            let next = &annotated.lines[line_idx];
            let next_discussion = annotated.comment_map.contains_key(&next.diff_idx)
                || annotated.pending_map.contains_key(&next.diff_idx);
            if !is_density_noise(mode, next, next_discussion) {
                break;
            }
            line_idx += 1;
        }

        let count = line_idx - start;
        if mode == DensityMode::Signal && count < SIGNAL_MIN_RUN {
            continue;
        }
        runs.insert(start, count);
    }
    runs
}

/// Map of run-start line index → run length for density-hidden lines.
/// Expanded runs (present in `expanded`) are omitted.
pub fn density_hidden_runs(
    annotated: &AnnotatedDiff,
    mode: DensityMode,
    file_index: usize,
    expanded: &HashSet<(usize, usize)>,
) -> HashMap<usize, usize> {
    density_noise_runs(annotated, mode)
        .into_iter()
        .filter(|(start, _)| !expanded.contains(&(file_index, *start)))
        .collect()
}

pub fn density_change_summary(lines: &[AnnotatedLine]) -> String {
    let added = lines
        .iter()
        .filter(|line| line.kind == AnnotatedLineKind::Added)
        .count();
    let removed = lines
        .iter()
        .filter(|line| line.kind == AnnotatedLineKind::Removed)
        .count();
    let renamed = if !lines.is_empty() && lines.iter().all(|line| line.is_substitution) {
        " renamed"
    } else {
        ""
    };
    format!("+{added} -{removed}{renamed} · zx expand")
}

pub fn density_placeholder_label(mode: DensityMode, count: usize) -> String {
    match mode {
        DensityMode::Normal => format!(" ⋯ {count} lines ⋯"),
        DensityMode::Signal => format!(" ⋯ {count} low-signal lines ⋯"),
    }
}

/// Peek label for signal folds: keep the first line, append hidden extras.
pub fn density_signal_peek(content: &str, run_len: usize) -> String {
    let trimmed = content.trim_end();
    let extra = run_len.saturating_sub(1);
    if extra == 0 {
        trimmed.to_string()
    } else if trimmed.is_empty() {
        format!("··· +{extra}")
    } else {
        format!("{trimmed}  ··· +{extra}")
    }
}

/// Pick the first non-blank line in a signal-fold run for the peek label.
///
/// Returns `(offset_within_run, peek_text)`. Offset is 0 when every line is blank.
pub fn density_signal_peek_for_run(
    lines: &[AnnotatedLine],
    start: usize,
    run_len: usize,
) -> (usize, String) {
    let end = (start + run_len).min(lines.len());
    let offset = lines[start..end]
        .iter()
        .position(|line| !line.content.trim().is_empty())
        .unwrap_or(0);
    let content = lines
        .get(start + offset)
        .map(|line| line.content.as_str())
        .unwrap_or("");
    (offset, density_signal_peek(content, run_len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::ci::CiAnnotation;
    use crate::types::DiffFile;

    fn is_low_signal_file(file: &DiffFile, ignore_whitespace: bool) -> bool {
        file_signal(
            file,
            0,
            &MovedCodeMap::empty(),
            &PrSubstitutions::default(),
            ignore_whitespace,
        )
        .is_low_signal()
    }

    fn line(kind: AnnotatedLineKind, importance: LineImportance, diff_idx: usize) -> AnnotatedLine {
        AnnotatedLine {
            diff_idx,
            old_line: Some(1),
            new_line: Some(1),
            kind,
            content: "x".into(),
            paired_content: None,
            is_moved: false,
            ci_annotations: Vec::new(),
            importance,
            is_indent_only: false,
            is_adaptive_hidden: false,
            is_reformat_significant: false,
            is_substitution: false,
        }
    }

    fn annotated(lines: Vec<AnnotatedLine>) -> AnnotatedDiff {
        AnnotatedDiff {
            lines,
            paired_blocks: Vec::new(),
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: Vec::new(),
        }
    }

    #[test]
    fn signal_summary_counts_both_sides_and_explains_expansion() {
        let lines = vec![
            line(AnnotatedLineKind::Removed, LineImportance::Low, 0),
            line(AnnotatedLineKind::Added, LineImportance::Low, 1),
            line(AnnotatedLineKind::Added, LineImportance::Low, 2),
        ];
        assert_eq!(density_change_summary(&lines), "+2 -1 · zx expand");
        assert_eq!(density_change_summary(&lines[..1]), "+0 -1 · zx expand");
        assert_eq!(density_change_summary(&lines[1..]), "+2 -0 · zx expand");
    }

    #[test]
    fn normal_mode_never_hides() {
        let l = line(AnnotatedLineKind::Added, LineImportance::Trivial, 0);
        assert!(!is_density_noise(DensityMode::Normal, &l, false));
    }

    #[test]
    fn low_signal_file_requires_every_change_to_be_low_importance() {
        let low_signal = DiffFile::from_patch(
            "src/imports.rs",
            "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
            "modified",
        );
        let mixed = DiffFile::from_patch(
            "src/mixed.rs",
            "@@ -1,1 +1,2 @@\n-use old::Thing;\n+use new::Thing;\n+let value = 1;",
            "modified",
        );
        let normal_single = DiffFile::from_patch(
            "src/value.rs",
            "@@ -1,0 +1,1 @@\n+let value = 1;",
            "modified",
        );
        let mut truncated = low_signal.clone();
        truncated.truncated = true;
        let status_only = DiffFile::from_status("image.png", "modified");

        assert!(is_low_signal_file(&low_signal, false));
        assert!(!is_low_signal_file(&mixed, false));
        assert!(!is_low_signal_file(&normal_single, false));
        assert!(!is_low_signal_file(&truncated, false));
        assert!(!is_low_signal_file(&status_only, false));
    }

    #[test]
    fn low_signal_file_ignores_whitespace_only_changes_before_classifying() {
        let low_signal_after_filter = DiffFile::from_patch(
            "src/imports.rs",
            "@@ -1,2 +1,3 @@\n-    let old = 1;\n+  let old = 1;\n-use old::Thing;\n+use new::Thing;\n+// explain the import",
            "modified",
        );
        let ordinary_change_after_filter = DiffFile::from_patch(
            "src/mixed.rs",
            "@@ -1,2 +1,3 @@\n-    let old = 1;\n+  let old = 1;\n-use old::Thing;\n+use new::Thing;\n+let value = 1;",
            "modified",
        );

        assert!(is_low_signal_file(&low_signal_after_filter, true));
        assert!(!is_low_signal_file(&ordinary_change_after_filter, true));
    }

    #[test]
    fn signal_folds_doc_comment_with_blank_star_line_as_one_run() {
        let file = DiffFile::from_patch(
            "src/use_on_close.ts",
            "@@ -8,1 +8,8 @@\n };\n+/**\n+ * Called when closed.\n+ * Describes the callback.\n+ *   \n+ * React Aria calls onOpenChange.\n+ * Only handles user actions.\n+ */",
            "modified",
        );
        let diff = crate::pipeline::annotate::annotate_diff(
            &file.hunks,
            &crate::moved::MovedCodeMap::empty(),
            0,
            &[],
            &[],
            &file.path,
            false,
            None,
        );
        let start = diff
            .lines
            .iter()
            .position(|line| line.content == "/**")
            .unwrap();
        assert_eq!(
            density_noise_runs(&diff, DensityMode::Signal),
            HashMap::from([(start, 7)])
        );
        assert!(is_low_signal_file(&file, false));
    }

    #[test]
    fn signal_folds_low_and_trivial_changes_only() {
        let trivial = line(AnnotatedLineKind::Added, LineImportance::Trivial, 0);
        let low = line(AnnotatedLineKind::Removed, LineImportance::Low, 1);
        let medium = line(AnnotatedLineKind::Added, LineImportance::Medium, 2);
        let context = line(AnnotatedLineKind::Context, LineImportance::High, 3);

        assert!(is_density_noise(DensityMode::Signal, &trivial, false));
        assert!(is_density_noise(DensityMode::Signal, &low, false));
        assert!(!is_density_noise(DensityMode::Signal, &medium, false));
        assert!(!is_density_noise(DensityMode::Signal, &context, false));
    }

    #[test]
    fn discussion_and_ci_keep_line() {
        let mut with_ci = line(AnnotatedLineKind::Added, LineImportance::Trivial, 0);
        with_ci.ci_annotations = vec![CiAnnotation {
            path: "a.rs".into(),
            start_line: 1,
            end_line: 1,
            level: crate::pipeline::ci::AnnotationLevel::Failure,
            message: "err".into(),
            title: String::new(),
            check_name: "ci".into(),
        }];
        assert!(!is_density_noise(DensityMode::Signal, &with_ci, false));

        let low = line(AnnotatedLineKind::Added, LineImportance::Low, 1);
        assert!(!is_density_noise(DensityMode::Signal, &low, true));
    }

    #[test]
    fn adaptive_and_indent_left_to_other_folds() {
        let mut adaptive = line(AnnotatedLineKind::Added, LineImportance::Trivial, 0);
        adaptive.is_adaptive_hidden = true;
        assert!(!is_density_noise(DensityMode::Signal, &adaptive, false));

        let mut indent = line(AnnotatedLineKind::Added, LineImportance::Trivial, 1);
        indent.is_indent_only = true;
        assert!(!is_density_noise(DensityMode::Signal, &indent, false));
    }

    #[test]
    fn density_runs_group_consecutive_noise() {
        let diff = annotated(vec![
            line(AnnotatedLineKind::HunkHeader, LineImportance::High, 0),
            line(AnnotatedLineKind::Added, LineImportance::Trivial, 1),
            line(AnnotatedLineKind::Added, LineImportance::Low, 2),
            line(AnnotatedLineKind::Added, LineImportance::Medium, 3),
            line(AnnotatedLineKind::Removed, LineImportance::Trivial, 4),
            line(AnnotatedLineKind::Removed, LineImportance::Low, 5),
            line(AnnotatedLineKind::Removed, LineImportance::Low, 6),
        ]);
        let runs = density_hidden_runs(&diff, DensityMode::Signal, 0, &HashSet::new());
        // Signal requires SIGNAL_MIN_RUN (3); the Trivial+Low run is only 2
        assert!(!runs.contains_key(&1));
        assert!(!runs.contains_key(&3));
        assert_eq!(runs.get(&4), Some(&3));
    }

    #[test]
    fn signal_runs_require_minimum_length() {
        let short = annotated(vec![
            line(AnnotatedLineKind::Added, LineImportance::Low, 0),
            line(AnnotatedLineKind::Added, LineImportance::Low, 1),
        ]);
        assert!(density_hidden_runs(&short, DensityMode::Signal, 0, &HashSet::new()).is_empty());

        let long = annotated(vec![
            line(AnnotatedLineKind::Added, LineImportance::Low, 0),
            line(AnnotatedLineKind::Added, LineImportance::Low, 1),
            line(AnnotatedLineKind::Added, LineImportance::Trivial, 2),
        ]);
        let runs = density_hidden_runs(&long, DensityMode::Signal, 0, &HashSet::new());
        assert_eq!(runs.get(&0), Some(&3));
    }

    #[test]
    fn density_runs_respect_expanded_and_discussion() {
        let mut diff = annotated(vec![
            line(AnnotatedLineKind::Added, LineImportance::Low, 0),
            line(AnnotatedLineKind::Added, LineImportance::Low, 1),
            line(AnnotatedLineKind::Added, LineImportance::Trivial, 2),
            line(AnnotatedLineKind::Added, LineImportance::Low, 3),
            line(AnnotatedLineKind::Added, LineImportance::Low, 4),
            line(AnnotatedLineKind::Added, LineImportance::Low, 5),
        ]);
        diff.comment_map.insert(1, vec![0]);

        let expanded = HashSet::from([(0usize, 2usize)]);
        let runs = density_hidden_runs(&diff, DensityMode::Signal, 0, &expanded);
        // line 1 has discussion → [0] alone is too short for Signal
        assert!(!runs.contains_key(&0));
        // run starting at 2 (trivial+3 lows) is expanded
        assert!(!runs.contains_key(&2));
    }

    #[test]
    fn placeholder_labels_describe_mode() {
        assert_eq!(
            density_placeholder_label(DensityMode::Normal, 3),
            " ⋯ 3 lines ⋯"
        );
        assert_eq!(
            density_placeholder_label(DensityMode::Signal, 3),
            " ⋯ 3 low-signal lines ⋯"
        );
    }

    #[test]
    fn signal_peek_keeps_first_line_with_extra_count() {
        assert_eq!(
            density_signal_peek("use std::collections::HashMap;", 5),
            "use std::collections::HashMap;  ··· +4"
        );
        assert_eq!(
            density_signal_peek("  // trailing  ", 3),
            "  // trailing  ··· +2"
        );
    }

    #[test]
    fn signal_peek_skips_blank_lines_in_run() {
        let mut blank = line(AnnotatedLineKind::Added, LineImportance::Trivial, 0);
        blank.content = "   ".into();
        blank.new_line = Some(413);
        let mut blank2 = line(AnnotatedLineKind::Added, LineImportance::Trivial, 1);
        blank2.content = String::new();
        blank2.new_line = Some(414);
        let mut named = line(AnnotatedLineKind::Added, LineImportance::Low, 2);
        named.content = "name: GetDevice".into();
        named.new_line = Some(415);
        let mut more = line(AnnotatedLineKind::Added, LineImportance::Low, 3);
        more.content = "SELECT 1;".into();
        more.new_line = Some(416);

        let diff = annotated(vec![blank, blank2, named, more]);
        let (offset, text) = density_signal_peek_for_run(&diff.lines, 0, 4);
        assert_eq!(offset, 2);
        assert_eq!(text, "name: GetDevice  ··· +3");
    }

    #[test]
    fn density_mode_toggles_signal() {
        assert_eq!(DensityMode::Normal.toggle_signal(), DensityMode::Signal);
        assert_eq!(DensityMode::Signal.toggle_signal(), DensityMode::Normal);
    }

    fn make_file(path: &str, patch: &str) -> DiffFile {
        DiffFile::from_patch(path, patch, "modified")
    }

    fn relocated_function_files() -> [DiffFile; 3] {
        [
            make_file(
                "source.rs",
                "@@ -1,4 +1,0 @@\n-fn total(values: &[u32]) -> u32 {\n-    let sum = values.iter().sum();\n-    sum + offset()\n-}\n",
            ),
            make_file(
                "destination.rs",
                "@@ -1,0 +1,4 @@\n+fn total(values: &[u32]) -> u32 {\n+    let sum = values.iter().sum();\n+    sum + offset()\n+}\n",
            ),
            make_file(
                "edited.rs",
                "@@ -1,0 +1,5 @@\n+fn total(values: &[u32]) -> u32 {\n+    let sum = values.iter().sum();\n+    sum + offset()\n+}\n+let unrelated = compute_something_else();\n",
            ),
        ]
    }

    #[test]
    fn file_whose_changes_all_moved_is_moved_only_despite_unmatchable_short_lines() {
        let files = relocated_function_files();
        let map = crate::moved::detect_moved_code(&files[..2], 3);

        for whitespace in [false, true] {
            assert!(
                file_signal(&files[0], 0, &map, &PrSubstitutions::default(), whitespace)
                    .is_mechanical()
            );
            assert!(
                file_signal(&files[1], 1, &map, &PrSubstitutions::default(), whitespace)
                    .is_mechanical()
            );
        }
    }

    #[test]
    fn file_with_a_change_that_did_not_move_is_not_moved_only() {
        let files = relocated_function_files();
        assert!(files.iter().all(|file| !file.truncated));
        let map = crate::moved::detect_moved_code(&[files[0].clone(), files[2].clone()], 3);

        assert!(
            file_signal(&files[0], 0, &map, &PrSubstitutions::default(), false).is_mechanical()
        );
        assert!(
            !file_signal(&files[2], 1, &map, &PrSubstitutions::default(), false).is_mechanical()
        );
    }

    #[test]
    fn file_without_moved_lines_is_not_moved_only() {
        let short_only = make_file("braces.rs", "@@ -1,1 +1,0 @@\n-}\n");

        assert!(
            !file_signal(
                &short_only,
                0,
                &MovedCodeMap::empty(),
                &PrSubstitutions::default(),
                false
            )
            .is_mechanical()
        );
    }

    #[test]
    fn fold_summary_says_renamed_when_every_hidden_line_is_a_rename() {
        let mut renamed = vec![
            line(AnnotatedLineKind::Removed, LineImportance::Low, 0),
            line(AnnotatedLineKind::Added, LineImportance::Low, 1),
            line(AnnotatedLineKind::Removed, LineImportance::Low, 2),
        ];
        for line in &mut renamed {
            line.is_substitution = true;
        }
        assert_eq!(
            density_change_summary(&renamed),
            "+1 -2 renamed · zx expand"
        );
        renamed[2].is_substitution = false;
        assert_eq!(density_change_summary(&renamed), "+1 -2 · zx expand");
    }

    #[test]
    fn substitution_lines_count_separately_from_signal() {
        let files = vec![
            make_file(
                "src/core.rs",
                "@@ -1,1 +1,1 @@\n-fn load_config() {\n+fn read_config() {",
            ),
            make_file(
                "src/main.rs",
                "@@ -1,1 +1,2 @@\n-    load_config();\n+    read_config();\n+    let extra = compute();",
            ),
        ];
        let subs = crate::pipeline::substitution::detect_pr_substitutions(&files, false);
        let signal = file_signal(&files[1], 1, &MovedCodeMap::empty(), &subs, false);

        assert_eq!(signal.substitution, 2);
        assert_eq!(signal.signal, 1);
        assert!(!signal.is_mechanical());
        let renamed_only = make_file(
            "src/main.rs",
            "@@ -1,1 +1,1 @@\n-    load_config();\n+    read_config();",
        );
        assert!(
            file_signal(&renamed_only, 1, &MovedCodeMap::empty(), &subs, false).is_mechanical()
        );
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        fn annotated_line_strategy()
        -> impl Strategy<Value = (AnnotatedLineKind, LineImportance, bool, bool)> {
            let kind = prop_oneof![
                Just(AnnotatedLineKind::Added),
                Just(AnnotatedLineKind::Removed),
                Just(AnnotatedLineKind::Context),
                Just(AnnotatedLineKind::HunkHeader),
            ];
            let importance = prop_oneof![
                Just(LineImportance::Critical),
                Just(LineImportance::High),
                Just(LineImportance::Medium),
                Just(LineImportance::Low),
                Just(LineImportance::Trivial),
            ];
            (kind, importance, any::<bool>(), any::<bool>())
        }

        proptest! {
            #[test]
            fn density_noise_and_hidden_runs_are_disjoint_and_in_bounds(
                specs in prop::collection::vec(annotated_line_strategy(), 0..40),
                expanded_starts in prop::collection::hash_set(0usize..40, 0..10),
            ) {
                let mut lines = Vec::with_capacity(specs.len());
                let mut comment_map = HashMap::new();
                for (idx, (kind, importance, is_sub, has_comment)) in specs.into_iter().enumerate() {
                    let mut l = line(kind, importance, idx);
                    l.is_substitution = is_sub;
                    if has_comment {
                        comment_map.insert(idx, vec![0]);
                    }
                    lines.push(l);
                }
                let annotated = AnnotatedDiff {
                    lines,
                    paired_blocks: Vec::new(),
                    comment_map,
                    pending_map: HashMap::new(),
                    substitutions: Vec::new(),
                };

                prop_assert!(density_noise_runs(&annotated, DensityMode::Normal).is_empty());

                let runs = density_noise_runs(&annotated, DensityMode::Signal);
                let mut covered = vec![false; annotated.lines.len()];
                for (&start, &len) in &runs {
                    prop_assert!(len >= SIGNAL_MIN_RUN);
                    prop_assert!(start + len <= annotated.lines.len());
                    for slot in &mut covered[start..start + len] {
                        prop_assert!(!*slot, "runs must be disjoint");
                        *slot = true;
                    }
                    for pos in start..start + len {
                        let l = &annotated.lines[pos];
                        let has_disc = annotated.comment_map.contains_key(&l.diff_idx);
                        prop_assert!(is_density_noise(DensityMode::Signal, l, has_disc));
                    }
                }

                let expanded: HashSet<(usize, usize)> =
                    expanded_starts.into_iter().map(|s| (0, s)).collect();
                let hidden = density_hidden_runs(&annotated, DensityMode::Signal, 0, &expanded);
                for (&start, &len) in &hidden {
                    prop_assert_eq!(runs.get(&start), Some(&len));
                    prop_assert!(!expanded.contains(&(0, start)));
                }
                for (&start, &len) in &runs {
                    if !expanded.contains(&(0, start)) {
                        prop_assert_eq!(hidden.get(&start), Some(&len));
                    }
                }
            }
        }
    }
}
