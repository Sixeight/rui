use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct CiAnnotation {
    pub path: String,
    pub start_line: u64,
    pub end_line: u64,
    pub level: AnnotationLevel,
    pub message: String,
    pub title: String,
    pub check_name: String,
}

#[derive(Debug, Clone, PartialEq)]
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
