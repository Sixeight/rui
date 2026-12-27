use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiAnnotation {
    pub path: String,
    pub start_line: u64,
    pub end_line: u64,
    pub level: AnnotationLevel,
    pub message: String,
    pub title: String,
    pub check_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnnotationLevel {
    Failure,
    Warning,
    Notice,
}

/// key: file path, value: annotations sorted by line
pub type CiAnnotationMap = HashMap<String, Vec<CiAnnotation>>;

pub fn build_annotation_map(annotations: Vec<CiAnnotation>) -> CiAnnotationMap {
    let mut map: CiAnnotationMap = HashMap::new();
    for ann in annotations {
        map.entry(ann.path.clone()).or_default().push(ann);
    }
    for anns in map.values_mut() {
        anns.sort_by_key(|a| a.start_line);
    }
    map
}

/// Return all annotations covering `line_no` from a slice sorted by `start_line`.
pub fn lookup_ci_annotations(anns: &[CiAnnotation], line_no: u64) -> Vec<CiAnnotation> {
    // `anns` is sorted by `start_line`, so `a.start_line <= line_no` is monotonic;
    // every entry at or after `end` starts past `line_no`.
    let end = anns.partition_point(|a| a.start_line <= line_no);
    anns[..end]
        .iter()
        .filter(|a| a.end_line >= line_no)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ann(id: usize, start: u64, end: u64) -> CiAnnotation {
        CiAnnotation {
            path: "src/lib.rs".into(),
            start_line: start,
            end_line: end,
            level: AnnotationLevel::Warning,
            message: format!("m{id}"),
            title: "t".into(),
            check_name: "c".into(),
        }
    }

    proptest! {
        #[test]
        fn lookup_ci_annotations_matches_linear_scan(
            spans in prop::collection::vec((1u64..=30, 0u64..=15), 0..20),
            query in 1u64..=35,
        ) {
            let input: Vec<CiAnnotation> = spans
                .into_iter()
                .enumerate()
                .map(|(idx, (s, len))| ann(idx, s, s + len))
                .collect();
            let map = build_annotation_map(input);
            let sorted = map.get("src/lib.rs").map(Vec::as_slice).unwrap_or(&[]);

            let actual = lookup_ci_annotations(sorted, query);
            let expected: Vec<CiAnnotation> = sorted
                .iter()
                .filter(|a| a.start_line <= query && query <= a.end_line)
                .cloned()
                .collect();

            prop_assert_eq!(actual, expected);
        }
    }
}
