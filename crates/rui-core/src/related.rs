use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::local;
use crate::moved::MovedCodeMap;
use crate::source::{FileImports, SourceAnalyzer};
use crate::types::{DiffFile, DiffLine, DiffWalkKind, walk_diff};

const MIN_STEM_LEN: usize = 3;

/// Stems that are too common for bare-name matching on import lines.
const AMBIGUOUS_STEMS: &[&str] = &[
    "mod", "lib", "main", "index", "app", "src", "test", "tests", "spec", "types", "type", "util",
    "utils", "common", "shared", "config", "error", "errors", "const", "consts",
];

/// Combined relatedness: cross-file moved pairs + dependency edges.
fn representatives_with_edges(
    file_count: usize,
    moved: &MovedCodeMap,
    import_edges: &[(usize, usize)],
) -> Vec<usize> {
    let mut parent: Vec<usize> = (0..file_count).collect();

    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }

    fn union(parent: &mut [usize], a: usize, b: usize) {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra != rb {
            parent[rb] = ra;
        }
    }

    let moved_reps = moved.related_representatives(file_count);
    for (i, &j) in moved_reps.iter().enumerate().take(file_count) {
        if i != j {
            union(&mut parent, i, j);
        }
    }

    for &(importer, dependency) in import_edges {
        if importer < file_count && dependency < file_count {
            union(&mut parent, importer, dependency);
        }
    }

    for i in 0..file_count {
        let _ = find(&mut parent, i);
    }
    parent
}

/// Order visible file indices for Deps sort.
///
/// Rules (Asc):
/// 1. Sort non-test files by dependency clusters (moved + import), with shared
///    dependencies first.
/// 2. Place each cluster by its strongest dependency, then category→path.
/// 3. Attach each test file immediately after its matching implementation.
/// 4. Unmatched tests follow in path order.
///
/// `desc` reverses the final list.
pub fn order_related_files(
    indices: &[usize],
    files: &[DiffFile],
    moved: &MovedCodeMap,
    import_edges: &[(usize, usize)],
    desc: bool,
) -> Vec<usize> {
    order_related_files_base(indices, files, moved, import_edges, None, desc)
}

/// Order visible file indices for Deps sort, keeping all-low-signal clusters
/// below regular clusters while making low-signal siblings a soft tie-breaker
/// inside mixed clusters. Low signal wins among currently-ready files; hard
/// dependency edges and implementation/test adjacency still win.
pub fn order_related_files_with_low_signal(
    indices: &[usize],
    files: &[DiffFile],
    moved: &MovedCodeMap,
    import_edges: &[(usize, usize)],
    low_signal: &HashSet<usize>,
    desc: bool,
) -> Vec<usize> {
    let ordered =
        order_related_files_base(indices, files, moved, import_edges, Some(low_signal), desc);
    if low_signal.is_empty() {
        return ordered;
    }

    prioritize_low_signal_units(&ordered, files, moved, import_edges, low_signal, desc)
}

fn order_related_files_base(
    indices: &[usize],
    files: &[DiffFile],
    moved: &MovedCodeMap,
    import_edges: &[(usize, usize)],
    low_signal: Option<&HashSet<usize>>,
    desc: bool,
) -> Vec<usize> {
    let mut non_tests = Vec::new();
    let mut tests = Vec::new();
    for &i in indices {
        if files[i].is_test {
            tests.push(i);
        } else {
            non_tests.push(i);
        }
    }

    let import_edges: Vec<(usize, usize)> = import_edges
        .iter()
        .copied()
        .filter(|&(importer, dependency)| !files[importer].is_test && !files[dependency].is_test)
        .collect();

    let ordered_non_tests =
        order_non_test_files(&non_tests, files, moved, &import_edges, low_signal);
    let mut result = attach_tests_after_impls(&ordered_non_tests, &tests, files);

    if desc {
        result.reverse();
    }
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RelatedUnit {
    Group(usize),
    UnmatchedTest(usize),
}

fn prioritize_low_signal_units(
    ordered: &[usize],
    files: &[DiffFile],
    moved: &MovedCodeMap,
    import_edges: &[(usize, usize)],
    low_signal: &HashSet<usize>,
    desc: bool,
) -> Vec<usize> {
    let ascending: Vec<usize> = if desc {
        ordered.iter().rev().copied().collect()
    } else {
        ordered.to_vec()
    };
    let non_test_order: Vec<usize> = ascending
        .iter()
        .copied()
        .filter(|&i| !files[i].is_test)
        .collect();
    let non_test_edges: Vec<(usize, usize)> = import_edges
        .iter()
        .copied()
        .filter(|&(importer, dependency)| !files[importer].is_test && !files[dependency].is_test)
        .collect();
    let reps = representatives_with_edges(files.len(), moved, &non_test_edges);
    let mut unit_for_file = HashMap::new();
    for &i in ordered {
        let unit = if files[i].is_test {
            non_test_order
                .iter()
                .find(|&&impl_idx| test_matches_impl(&files[impl_idx].path, &files[i]))
                .map(|&impl_idx| RelatedUnit::Group(reps[impl_idx]))
                .unwrap_or(RelatedUnit::UnmatchedTest(i))
        } else {
            RelatedUnit::Group(reps[i])
        };
        unit_for_file.insert(i, unit);
    }

    let mut units: Vec<(RelatedUnit, Vec<usize>)> = Vec::new();
    let mut positions = HashMap::new();
    for &i in ordered {
        let unit = unit_for_file[&i];
        let position = *positions.entry(unit).or_insert_with(|| {
            units.push((unit, Vec::new()));
            units.len() - 1
        });
        units[position].1.push(i);
    }

    let mut result = Vec::with_capacity(ordered.len());
    for low in [false, true] {
        for (_, members) in &units {
            if members.iter().all(|i| low_signal.contains(i)) == low {
                result.extend(members);
            }
        }
    }
    result
}

fn order_non_test_files(
    indices: &[usize],
    files: &[DiffFile],
    moved: &MovedCodeMap,
    import_edges: &[(usize, usize)],
    low_signal: Option<&HashSet<usize>>,
) -> Vec<usize> {
    if indices.is_empty() {
        return Vec::new();
    }

    let reps = representatives_with_edges(files.len(), moved, import_edges);
    let dependency_ranks = dependency_ranks(files.len(), import_edges);
    let index_set: HashSet<usize> = indices.iter().copied().collect();
    let mut category_order = vec![0; files.len()];
    for &index in indices {
        category_order[index] = crate::types::FileCategory::from_file(&files[index]).sort_order();
    }
    if import_edges.is_empty() && indices.iter().all(|&index| reps[index] == index) {
        let mut ordered = indices.to_vec();
        ordered.sort_by(|&a, &b| file_category_then_path(files, &category_order, a, b));
        return ordered;
    }

    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for &i in indices {
        groups.entry(reps[i]).or_default().push(i);
    }

    let mut anchors: HashMap<usize, usize> = HashMap::new();
    for (&rep, members) in &groups {
        let anchor = *members
            .iter()
            .min_by(|&&a, &&b| file_category_then_path(files, &category_order, a, b))
            .expect("group is non-empty");
        anchors.insert(rep, anchor);
    }

    for members in groups.values_mut() {
        *members = topo_sort_group(
            members,
            files,
            import_edges,
            &index_set,
            &dependency_ranks,
            &category_order,
            low_signal,
            false,
        );
    }

    let group_priorities: HashMap<usize, DependencyRank> = groups
        .iter()
        .map(|(&rep, members)| {
            let priority = members
                .iter()
                .map(|&i| dependency_ranks[i])
                .max_by_key(dependency_rank_key)
                .expect("group is non-empty");
            (rep, priority)
        })
        .collect();
    let mut leaders: Vec<usize> = groups.keys().copied().collect();
    leaders.sort_by(|&ra, &rb| {
        dependency_rank_key(&group_priorities[&rb])
            .cmp(&dependency_rank_key(&group_priorities[&ra]))
            .then_with(|| {
                file_category_then_path(files, &category_order, anchors[&ra], anchors[&rb])
            })
    });

    let mut result = Vec::with_capacity(indices.len());
    for rep in leaders {
        result.extend_from_slice(&groups[&rep]);
    }
    result
}

/// Multi-file clusters connected by moved code or import/symbol dependencies,
/// ordered from dependency to dependent within each cluster and strongest
/// cluster first.
pub fn related_file_clusters(
    files: &[DiffFile],
    moved: &MovedCodeMap,
    import_edges: &[(usize, usize)],
) -> Vec<Vec<usize>> {
    let non_tests: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, file)| !file.is_test && !file.generated)
        .map(|(idx, _)| idx)
        .collect();
    if non_tests.len() < 2 {
        return Vec::new();
    }

    let non_test_set: HashSet<usize> = non_tests.iter().copied().collect();
    let non_test_edges: Vec<(usize, usize)> = import_edges
        .iter()
        .copied()
        .filter(|&(importer, dependency)| {
            non_test_set.contains(&importer) && non_test_set.contains(&dependency)
        })
        .collect();

    let reps = representatives_with_edges(files.len(), moved, &non_test_edges);
    let ranks = dependency_ranks(files.len(), &non_test_edges);
    let mut category_order = vec![0; files.len()];
    for &index in &non_tests {
        category_order[index] = crate::types::FileCategory::from_file(&files[index]).sort_order();
    }

    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for &index in &non_tests {
        groups.entry(reps[index]).or_default().push(index);
    }
    groups.retain(|_, members| members.len() >= 2);
    if groups.is_empty() {
        return Vec::new();
    }

    let mut anchors: HashMap<usize, usize> = HashMap::new();
    for (&rep, members) in &mut groups {
        let anchor = *members
            .iter()
            .min_by(|&&a, &&b| file_category_then_path(files, &category_order, a, b))
            .expect("group is non-empty");
        anchors.insert(rep, anchor);
        *members = topo_sort_group(
            members,
            files,
            &non_test_edges,
            &non_test_set,
            &ranks,
            &category_order,
            None,
            false,
        );
    }

    let group_priorities: HashMap<usize, DependencyRank> = groups
        .iter()
        .map(|(&rep, members)| {
            let priority = members
                .iter()
                .map(|&i| ranks[i])
                .max_by_key(dependency_rank_key)
                .expect("group is non-empty");
            (rep, priority)
        })
        .collect();
    let mut leaders: Vec<usize> = groups.keys().copied().collect();
    leaders.sort_by(|&ra, &rb| {
        groups[&rb]
            .len()
            .cmp(&groups[&ra].len())
            .then_with(|| {
                dependency_rank_key(&group_priorities[&rb])
                    .cmp(&dependency_rank_key(&group_priorities[&ra]))
            })
            .then_with(|| {
                file_category_then_path(files, &category_order, anchors[&ra], anchors[&rb])
            })
    });

    leaders
        .into_iter()
        .filter_map(|rep| groups.remove(&rep))
        .collect()
}

/// Insert each test immediately after the best-matching non-test impl.
fn attach_tests_after_impls(
    ordered_non_tests: &[usize],
    tests: &[usize],
    files: &[DiffFile],
) -> Vec<usize> {
    if tests.is_empty() {
        return ordered_non_tests.to_vec();
    }

    let mut remaining: Vec<usize> = tests.to_vec();
    remaining.sort_by(|&a, &b| files[a].path.cmp(&files[b].path));

    let mut result = Vec::with_capacity(ordered_non_tests.len() + tests.len());
    for &impl_idx in ordered_non_tests {
        result.push(impl_idx);
        let mut matched = Vec::new();
        remaining.retain(|&t| {
            if test_matches_impl(&files[impl_idx].path, &files[t]) {
                matched.push(t);
                false
            } else {
                true
            }
        });
        matched.sort_by(|&a, &b| files[a].path.cmp(&files[b].path));
        result.extend(matched);
    }
    result.extend(remaining);
    result
}

/// True when `test_file` looks like the test companion of `impl_path`.
fn test_matches_impl(impl_path: &str, test_file: &DiffFile) -> bool {
    let Some(impl_stem) = file_stem_lossy(impl_path) else {
        return false;
    };
    let Some(test_prod_stem) =
        production_stem_from_test_with_flag(&test_file.path, test_file.is_test)
    else {
        return false;
    };
    if !impl_stem.eq_ignore_ascii_case(&test_prod_stem) {
        return false;
    }
    // Prefer same directory; still allow same stem across dirs (e.g. src/ vs tests/).
    true
}

/// Find the visible implementation/test companion for the current file.
///
/// Same-directory matches win; otherwise path order makes ambiguous matches
/// deterministic.
pub fn counterpart_file_index(
    current_index: usize,
    candidate_indices: &[usize],
    files: &[DiffFile],
) -> Option<usize> {
    let current = files.get(current_index)?;
    let current_is_test = current.is_test;
    let current_dir = current
        .path
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");
    let current_extension = Path::new(&current.path).extension();

    let mut matches = candidate_indices
        .iter()
        .copied()
        .filter(|&index| index != current_index)
        .filter_map(|index| files.get(index).map(|file| (index, file)))
        .filter(|(_, file)| file.is_test != current_is_test)
        .filter(|(_, file)| {
            if current_is_test {
                test_matches_impl(&file.path, current)
            } else {
                test_matches_impl(&current.path, file)
            }
        })
        .collect::<Vec<_>>();

    matches.sort_by(|(_, a), (_, b)| {
        let a_dir = a.path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        let b_dir = b.path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        (a_dir != current_dir)
            .cmp(&(b_dir != current_dir))
            .then_with(|| {
                (Path::new(&a.path).extension() != current_extension)
                    .cmp(&(Path::new(&b.path).extension() != current_extension))
            })
            .then_with(|| a.path.cmp(&b.path))
    });
    matches.first().map(|(index, _)| *index)
}

fn file_stem_lossy(path: &str) -> Option<String> {
    let base = path.rsplit('/').next().unwrap_or(path);
    let stem = strip_source_extension(base);
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_string())
    }
}

#[cfg(test)]
fn production_stem_from_test(path: &str) -> Option<String> {
    production_stem_from_test_with_flag(path, crate::types::is_test_file(path))
}

fn production_stem_from_test_with_flag(path: &str, is_test: bool) -> Option<String> {
    if !is_test {
        return None;
    }
    let base = path.rsplit('/').next().unwrap_or(path);
    let lower = base.to_lowercase();
    let stem = strip_source_extension(&lower);

    if let Some(s) = stem
        .strip_suffix("_test")
        .or_else(|| stem.strip_suffix("_spec"))
    {
        return non_empty(s);
    }
    for marker in [
        ".test", ".spec", ".play", ".e2e", ".cy", ".stories", ".story", ".mock", ".stub", ".fake",
        ".fixture",
    ] {
        if let Some(s) = stem.strip_suffix(marker) {
            return non_empty(s);
        }
    }
    if let Some(s) = stem.strip_prefix("test_") {
        return non_empty(s);
    }
    // Directory-based and custom-configured test files often keep the
    // production basename (tests/foo.rs, qa/foo.rs).
    if !crate::types::is_test_file(path)
        || path.split('/').any(|p| {
            matches!(
                p,
                "tests"
                    | "test"
                    | "__tests__"
                    | "spec"
                    | "testing"
                    | "e2e"
                    | "integration"
                    | "cypress"
                    | "playwright"
            )
        })
    {
        return non_empty(stem);
    }
    None
}

fn non_empty(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// Topo-sort a related group: dependency before importer (Asc).
/// Cycles / no-edge nodes fall back to category→path. `desc` reverses the result.
#[allow(clippy::too_many_arguments)]
fn topo_sort_group(
    members: &[usize],
    files: &[DiffFile],
    import_edges: &[(usize, usize)],
    visible: &HashSet<usize>,
    dependency_ranks: &[DependencyRank],
    category_order: &[u8],
    low_signal: Option<&HashSet<usize>>,
    desc: bool,
) -> Vec<usize> {
    let member_set: HashSet<usize> = members.iter().copied().collect();
    if members.len() <= 1 {
        return members.to_vec();
    }

    // Edge dependency → importer ("dependency must appear before importer").
    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut indegree: HashMap<usize, usize> = members.iter().map(|&i| (i, 0)).collect();

    for &(importer, dependency) in import_edges {
        if !member_set.contains(&importer)
            || !member_set.contains(&dependency)
            || !visible.contains(&importer)
            || !visible.contains(&dependency)
            || importer == dependency
        {
            continue;
        }
        adj.entry(dependency).or_default().push(importer);
        *indegree.entry(importer).or_default() += 1;
        indegree.entry(dependency).or_default();
    }

    let cmp = |a: &usize, b: &usize| {
        dependency_priority_cmp(files, dependency_ranks, category_order, low_signal, *a, *b)
    };

    let mut ready: Vec<usize> = indegree
        .iter()
        .filter(|(_, deg)| **deg == 0)
        .map(|(&i, _)| i)
        .collect();
    ready.sort_by(cmp);

    let mut ordered = Vec::with_capacity(members.len());
    while let Some(node) = ready.first().copied() {
        ready.remove(0);
        ordered.push(node);
        if let Some(nexts) = adj.get(&node) {
            let mut newly_ready = Vec::new();
            for &n in nexts {
                if let Some(deg) = indegree.get_mut(&n) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        newly_ready.push(n);
                    }
                }
            }
            newly_ready.sort_by(cmp);
            for n in newly_ready {
                let pos = ready.binary_search_by(|x| cmp(x, &n)).unwrap_or_else(|p| p);
                ready.insert(pos, n);
            }
        }
    }

    if ordered.len() < members.len() {
        let mut rest: Vec<usize> = members
            .iter()
            .copied()
            .filter(|i| !ordered.contains(i))
            .collect();
        rest.sort_by(cmp);
        ordered.extend(rest);
    }

    if desc {
        ordered.reverse();
    }

    ordered
}

#[derive(Debug, Clone, Copy, Default)]
struct DependencyRank {
    direct_fan_in: usize,
    transitive_fan_in: usize,
}

fn dependency_rank_key(rank: &DependencyRank) -> (usize, usize) {
    (rank.transitive_fan_in, rank.direct_fan_in)
}

/// Count direct and transitive importers for each dependency.
///
/// The reverse graph is small here (the import graph is capped before this is
/// called), so a DFS per file keeps the ranking precise without another cache.
fn dependency_ranks(file_count: usize, edges: &[(usize, usize)]) -> Vec<DependencyRank> {
    let mut dependents = vec![HashSet::new(); file_count];
    for &(importer, dependency) in edges {
        if importer < file_count && dependency < file_count && importer != dependency {
            dependents[dependency].insert(importer);
        }
    }

    (0..file_count)
        .map(|dependency| {
            let mut transitive = HashSet::new();
            let mut pending: Vec<usize> = dependents[dependency].iter().copied().collect();
            while let Some(dependent) = pending.pop() {
                if dependent == dependency || !transitive.insert(dependent) {
                    continue;
                }
                pending.extend(dependents[dependent].iter().copied());
            }
            DependencyRank {
                direct_fan_in: dependents[dependency].len(),
                transitive_fan_in: transitive.len(),
            }
        })
        .collect()
}

fn dependency_priority_cmp(
    files: &[DiffFile],
    ranks: &[DependencyRank],
    category_order: &[u8],
    low_signal: Option<&HashSet<usize>>,
    a: usize,
    b: usize,
) -> std::cmp::Ordering {
    low_signal
        .map_or(std::cmp::Ordering::Equal, |indices| {
            indices.contains(&a).cmp(&indices.contains(&b))
        })
        .then_with(|| dependency_rank_key(&ranks[b]).cmp(&dependency_rank_key(&ranks[a])))
        .then_with(|| file_category_then_path(files, category_order, a, b))
}

fn file_category_then_path(
    files: &[DiffFile],
    category_order: &[u8],
    a: usize,
    b: usize,
) -> std::cmp::Ordering {
    category_order[a]
        .cmp(&category_order[b])
        .then_with(|| files[a].path.cmp(&files[b].path))
}

/// Directed file dependency edges: `(importer, dependency)`.
///
/// Combines import edges with unambiguous diff-local symbol references.
/// Dependency should appear above the importer in Deps Asc order.
pub fn import_dependency_edges(
    files: &[DiffFile],
    source_root: Option<&Path>,
) -> Vec<(usize, usize)> {
    import_dependency_edges_with_analyzer(files, source_root, None)
}

pub fn import_dependency_edges_with_analyzer(
    files: &[DiffFile],
    source_root: Option<&Path>,
    analyzer: Option<&dyn SourceAnalyzer>,
) -> Vec<(usize, usize)> {
    let mut edges = HashSet::new();

    for edge in heuristic_import_edges(files) {
        edges.insert(edge);
    }
    if let (Some(root), Some(analyzer)) = (source_root, analyzer) {
        for edge in source_import_edges(files, root, analyzer) {
            edges.insert(edge);
        }
    }
    // An import can sit outside the diff hunk; a unique symbol reference still
    // provides a safe diff-local dependency signal.
    for edge in crate::definition::symbol_dependency_edges(files, false) {
        edges.insert(edge);
    }

    let mut out: Vec<_> = edges.into_iter().collect();
    out.sort_unstable();
    out
}

fn heuristic_import_edges(files: &[DiffFile]) -> Vec<(usize, usize)> {
    let needles_per_file: Vec<Vec<String>> = files
        .iter()
        .enumerate()
        .map(|(i, f)| reference_needles(&f.path, i, files))
        .collect();

    let mut edges = HashSet::new();
    for (src, file) in files.iter().enumerate() {
        for line in import_like_lines(file) {
            for (dst, needles) in needles_per_file.iter().enumerate() {
                if src == dst {
                    continue;
                }
                if needles.iter().any(|n| line_references(&line, n)) {
                    // src imports dst
                    edges.insert((src, dst));
                }
            }
        }
    }
    edges.into_iter().collect()
}

fn source_import_edges(
    files: &[DiffFile],
    root: &Path,
    analyzer: &dyn SourceAnalyzer,
) -> Vec<(usize, usize)> {
    let imports: Vec<_> = files
        .iter()
        .enumerate()
        .filter_map(|(file_index, file)| {
            let source = local::read_file_content(root, &file.path)?;
            Some(FileImports {
                file_index,
                imports: analyzer.imports(&file.path, &source),
            })
        })
        .collect();
    let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
    analyzer
        .resolve_imports(&paths, &imports)
        .into_iter()
        .filter(|&(src, dst)| src < files.len() && dst < files.len() && src != dst)
        .collect()
}

fn import_like_lines(file: &DiffFile) -> Vec<String> {
    let mut lines = Vec::new();
    for item in walk_diff(&file.hunks) {
        let text = match item.kind {
            DiffWalkKind::Line(DiffLine::Added(s) | DiffLine::Context(s)) => s.as_str(),
            _ => continue,
        };
        let trimmed = text.trim();
        if is_import_like_line(trimmed) {
            lines.push(trimmed.to_string());
        }
    }
    lines
}

fn is_import_like_line(trimmed: &str) -> bool {
    trimmed.starts_with("import ")
        || trimmed.starts_with("use ")
        || trimmed.starts_with("from ")
        || trimmed.starts_with("require(")
        || trimmed.starts_with("#include")
        || trimmed.starts_with("pub use ")
}

fn reference_needles(path: &str, index: usize, files: &[DiffFile]) -> Vec<String> {
    let mut needles = Vec::new();
    let path_no_ext = strip_source_extension(path);
    let stem = path_no_ext.rsplit('/').next().unwrap_or(path_no_ext);

    if !path_no_ext.is_empty() && path_no_ext.contains('/') {
        needles.push(path_no_ext.to_string());
    }

    if let Some(rest) = path_no_ext.strip_prefix("src/") {
        let module = rest.replace('/', "::");
        if !module.is_empty() {
            needles.push(module.clone());
            needles.push(format!("crate::{module}"));
        }
    }

    if stem.len() >= MIN_STEM_LEN
        && !AMBIGUOUS_STEMS.contains(&stem)
        && files
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .all(|(_, f)| file_stem(&f.path) != stem)
    {
        needles.push(stem.to_string());
        needles.push(format!("./{stem}"));
        needles.push(format!("/{stem}"));
    }

    if path_no_ext.contains('/') {
        needles.push(path_no_ext.replace('/', "."));
    }

    needles.sort();
    needles.dedup();
    needles
}

fn file_stem(path: &str) -> &str {
    let no_ext = strip_source_extension(path);
    no_ext.rsplit('/').next().unwrap_or(no_ext)
}

fn strip_source_extension(path: &str) -> &str {
    const EXTS: &[&str] = &[
        ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".rs", ".go", ".py", ".rb", ".java", ".kt",
        ".swift", ".c", ".h", ".cc", ".cpp", ".hpp",
    ];
    for ext in EXTS {
        if let Some(rest) = path.strip_suffix(ext) {
            return rest;
        }
    }
    path
}

fn line_references(line: &str, needle: &str) -> bool {
    if needle.contains('/') || needle.contains("::") || needle.contains('.') {
        return line.contains(needle);
    }
    let bytes = line.as_bytes();
    let n = needle.as_bytes();
    let mut start = 0;
    while start + n.len() <= bytes.len() {
        if let Some(rel) = line[start..].find(needle) {
            let abs = start + rel;
            let before_ok = abs == 0 || !is_ident_byte(bytes[abs - 1]);
            let after = abs + n.len();
            let after_ok = after >= bytes.len() || !is_ident_byte(bytes[after]);
            if before_ok && after_ok {
                return true;
            }
            start = abs + 1;
        } else {
            break;
        }
    }
    false
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counterpart_file_index_moves_between_implementation_and_test() {
        let files = [
            make_file("src/user.ts", ""),
            make_file("src/user.test.ts", ""),
            make_file("src/other.ts", ""),
        ];

        assert_eq!(counterpart_file_index(0, &[0, 1, 2], &files), Some(1));
        assert_eq!(counterpart_file_index(1, &[0, 1, 2], &files), Some(0));
    }

    #[test]
    fn counterpart_file_index_prefers_same_directory_then_path_order() {
        let files = [
            make_file("src/user.ts", ""),
            make_file("tests/user.test.ts", ""),
            make_file("src/user.spec.ts", ""),
            make_file("src/user.test.ts", ""),
        ];

        assert_eq!(counterpart_file_index(0, &[0, 1, 2, 3], &files), Some(2));
    }

    #[test]
    fn counterpart_file_index_prefers_the_same_source_extension() {
        let files = [
            make_file("src/user.test.ts", ""),
            make_file("src/user.js", ""),
            make_file("src/user.ts", ""),
        ];

        assert_eq!(counterpart_file_index(0, &[0, 1, 2], &files), Some(2));
    }

    #[test]
    fn counterpart_file_index_ignores_candidates_outside_visible_files() {
        let files = [
            make_file("src/user.ts", ""),
            make_file("src/user.test.ts", ""),
        ];

        assert_eq!(counterpart_file_index(0, &[0], &files), None);
    }
    use crate::moved::detect_moved_code;
    use crate::types::DiffFile;

    fn make_file(path: &str, patch: &str) -> DiffFile {
        DiffFile::from_patch(path, patch, "modified")
    }

    #[test]
    fn import_edges_link_rust_use_to_module_path() {
        let importer = make_file(
            "src/app.rs",
            "@@ -1,1 +1,2 @@\n context\n+use crate::helper::run;\n",
        );
        let helper = make_file(
            "src/helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n",
        );
        let other = make_file(
            "src/other.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn noop() {}\n",
        );

        let edges = import_dependency_edges(&[importer, helper, other], None);
        assert!(
            edges.contains(&(0, 1)),
            "app.rs should link to helper.rs via use crate::helper; got {edges:?}"
        );
        assert!(
            !edges.iter().any(|&(a, b)| a == 2 || b == 2),
            "other.rs should stay unlinked; got {edges:?}"
        );
    }

    #[test]
    fn import_edges_link_ts_import_path() {
        let importer = make_file(
            "src/ui/list.ts",
            "@@ -1,1 +1,2 @@\n context\n+import { format } from \"./format\";\n",
        );
        let format = make_file(
            "src/ui/format.ts",
            "@@ -1,1 +1,2 @@\n context\n+export function format() {}\n",
        );
        let edges = import_dependency_edges(&[importer, format], None);
        assert!(
            edges.contains(&(0, 1)),
            "list.ts should link to format.ts; got {edges:?}"
        );
    }

    #[test]
    fn related_representatives_merges_import_and_moved_edges() {
        let a = make_file(
            "a.rs",
            "@@ -1,5 +1,2 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
        );
        let b = make_file(
            "b.rs",
            "@@ -1,2 +1,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
        );
        let c = make_file("c.rs", "@@ -1,1 +1,2 @@\n context\n+use helper::Thing;\n");
        let helper = make_file(
            "helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub struct Thing;\n",
        );
        let alone = make_file("alone.rs", "@@ -1,1 +1,2 @@\n context\n+fn alone() {}\n");

        let files = vec![a, b, c, helper, alone];
        let moved = detect_moved_code(&files, 3);
        let edges = import_dependency_edges(&files, None);
        let reps = representatives_with_edges(files.len(), &moved, &edges);

        assert_eq!(reps[0], reps[1], "moved pair a/b should share component");
        assert_eq!(
            reps[2], reps[3],
            "import pair c/helper should share component"
        );
        assert_ne!(
            reps[0], reps[2],
            "moved and import groups should stay separate"
        );
        assert_ne!(reps[4], reps[0]);
        assert_ne!(reps[4], reps[2]);
    }

    #[test]
    fn ambiguous_stem_does_not_link_unrelated_files() {
        let a = make_file(
            "src/util.rs",
            "@@ -1,1 +1,2 @@\n context\n+use crate::other::X;\n",
        );
        let b = make_file(
            "src/lib.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn main_like() {}\n",
        );
        let edges = import_dependency_edges(&[a, b], None);
        assert!(
            edges.is_empty(),
            "ambiguous stems must not create edges; got {edges:?}"
        );
    }

    #[test]
    fn symbol_references_add_a_dependency_edge_when_import_resolution_is_missing() {
        let importer = make_file(
            "src/app.rs",
            "@@ -1,1 +1,4 @@\n context\n+fn caller() {\n+    helper();\n+}\n",
        );
        let helper = make_file(
            "src/helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn helper() {}\n",
        );

        assert_eq!(
            import_dependency_edges(&[importer, helper], None),
            vec![(0, 1)]
        );
    }

    #[test]
    fn order_related_files_prioritizes_shared_dependencies_over_path_order() {
        let leaf = make_file("a_leaf.rs", "@@ -1,1 +1,2 @@\n context\n+fn leaf() {}\n");
        let core = make_file("z_core.rs", "@@ -1,1 +1,2 @@\n context\n+fn core() {}\n");
        let first_user = make_file(
            "z_first_user.rs",
            "@@ -1,1 +1,2 @@\n context\n+use crate::core;\n",
        );
        let second_user = make_file(
            "z_second_user.rs",
            "@@ -1,1 +1,2 @@\n context\n+use crate::core;\n",
        );
        let files = [leaf, core, first_user, second_user];

        let ordered = order_related_files(
            &[0, 1, 2, 3],
            &files,
            &MovedCodeMap::empty(),
            &[(2, 1), (3, 1)],
            false,
        );

        assert_eq!(
            ordered,
            vec![1, 2, 3, 0],
            "the shared dependency should lead its cluster even when its path sorts later"
        );
    }

    #[test]
    fn low_signal_sibling_is_last_inside_a_related_group() {
        let shared = make_file(
            "z_shared.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn shared() {}\n",
        );
        let low_signal = make_file("a_low.rs", "@@ -1,1 +1,2 @@\n context\n+use shared::run;\n");
        let regular = make_file(
            "b_regular.rs",
            "@@ -1,1 +1,2 @@\n context\n+let value = 1;\n",
        );
        let files = [shared, low_signal, regular];
        let low_signal_indices = HashSet::from([1]);

        let ordered = order_related_files_with_low_signal(
            &[0, 1, 2],
            &files,
            &MovedCodeMap::empty(),
            &[(1, 0), (2, 0)],
            &low_signal_indices,
            false,
        );

        assert_eq!(
            ordered,
            vec![0, 2, 1],
            "low-signal siblings should follow regular siblings without leaving the group"
        );
    }

    #[test]
    fn low_signal_sibling_is_last_even_when_its_dependency_rank_is_higher() {
        let low_signal = make_file(
            "a_resolver.rs",
            "@@ -1,1 +1,2 @@\n context\n+use shared::run;\n",
        );
        let regular = make_file(
            "b_settings.rs",
            "@@ -1,1 +1,2 @@\n context\n+let value = 1;\n",
        );
        let shared_importer = make_file(
            "c_shared_user.rs",
            "@@ -1,1 +1,2 @@\n context\n+use a_resolver::run;\n",
        );
        let another_importer = make_file(
            "d_another_user.rs",
            "@@ -1,1 +1,2 @@\n context\n+use a_resolver::run;\n",
        );
        let files = [low_signal, regular, shared_importer, another_importer];
        let low_signal_indices = HashSet::from([0]);

        let ordered = order_related_files_with_low_signal(
            &[0, 1, 2, 3],
            &files,
            &MovedCodeMap::empty(),
            &[(2, 0), (2, 1), (3, 0)],
            &low_signal_indices,
            false,
        );

        assert_eq!(
            ordered,
            vec![1, 0, 2, 3],
            "low-signal siblings should be last before dependent importers"
        );
    }

    #[test]
    fn order_related_files_puts_dependencies_before_importers() {
        let importer = make_file(
            "a_app.rs",
            "@@ -1,1 +1,2 @@\n context\n+use z_helper::run;\n",
        );
        let helper = make_file(
            "z_helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n",
        );
        let files = [importer, helper];
        let moved = MovedCodeMap::empty();

        let asc = order_related_files(
            &[0, 1],
            &files,
            &moved,
            &import_dependency_edges(&files, None),
            false,
        );
        assert_eq!(asc, vec![1, 0], "Asc: dependency above importer");

        let low_signal_asc = order_related_files_with_low_signal(
            &[0, 1],
            &files,
            &moved,
            &import_dependency_edges(&files, None),
            &HashSet::from([1]),
            false,
        );
        assert_eq!(
            low_signal_asc,
            vec![1, 0],
            "low-signal dependency must stay above its importer"
        );

        let desc = order_related_files(
            &[0, 1],
            &files,
            &moved,
            &import_dependency_edges(&files, None),
            true,
        );
        assert_eq!(desc, vec![0, 1], "Desc: reverse topo");
    }

    #[test]
    fn order_related_files_anchors_group_by_earliest_path_not_dependency() {
        let importer = make_file(
            "a_app.rs",
            "@@ -1,1 +1,2 @@\n context\n+use z_helper::run;\n",
        );
        let mid = DiffFile::from_status("mid.rs", "modified");
        let helper = make_file(
            "z_helper.rs",
            "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n",
        );
        let files = [importer, mid, helper];
        let moved = MovedCodeMap::empty();

        let ordered = order_related_files(
            &[0, 1, 2],
            &files,
            &moved,
            &import_dependency_edges(&files, None),
            false,
        );
        // Group {a_app,z_helper} anchors at a_app; within: z_helper then a_app; then mid.
        assert_eq!(ordered, vec![2, 0, 1]);
    }

    #[test]
    fn order_related_files_keeps_test_immediately_after_impl() {
        let helper = make_file("helper.rs", "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n");
        let app = make_file("app.rs", "@@ -1,1 +1,2 @@\n context\n+use helper::run;\n");
        let other = DiffFile::from_status("other.rs", "modified");
        let app_test = make_file(
            "app_test.rs",
            "@@ -1,1 +1,2 @@\n context\n+use app::main_like;\n",
        );
        // Without pairing, topo among all four could put other between app and app_test.
        let files = [helper, app, other, app_test];
        let moved = MovedCodeMap::empty();

        let ordered = order_related_files(
            &[0, 1, 2, 3],
            &files,
            &moved,
            &import_dependency_edges(&files, None),
            false,
        );
        let app_pos = ordered.iter().position(|&i| i == 1).unwrap();
        let test_pos = ordered.iter().position(|&i| i == 3).unwrap();
        assert_eq!(
            test_pos,
            app_pos + 1,
            "app_test must sit directly under app; got {ordered:?}"
        );
        assert_eq!(
            ordered[0], 0,
            "helper (dep) should come first; got {ordered:?}"
        );
    }

    #[test]
    fn production_stem_from_test_recognizes_common_patterns() {
        assert_eq!(
            production_stem_from_test("src/foo_test.rs").as_deref(),
            Some("foo")
        );
        assert_eq!(
            production_stem_from_test("src/foo.test.ts").as_deref(),
            Some("foo")
        );
        assert_eq!(
            production_stem_from_test("tests/foo.rs").as_deref(),
            Some("foo")
        );
        assert_eq!(production_stem_from_test("src/foo.rs"), None);
    }

    #[test]
    fn counterpart_and_order_respect_custom_is_test_flag() {
        let impl_file = make_file("src/login.rs", "@@ -1 +1 @@\n-old\n+new\n");
        let mut custom_test = make_file("qa/login.rs", "@@ -1 +1 @@\n-old\n+new\n");
        custom_test.is_test = true;
        let other_impl = make_file("src/zebra.rs", "@@ -1 +1 @@\n-old\n+new\n");
        let files = vec![custom_test, other_impl, impl_file];

        assert_eq!(counterpart_file_index(2, &[0, 1, 2], &files), Some(0));
        assert_eq!(counterpart_file_index(0, &[0, 1, 2], &files), Some(2));

        let ordered = order_related_files(&[0, 1, 2], &files, &MovedCodeMap::empty(), &[], false);
        assert_eq!(ordered, vec![2, 0, 1]);
    }
}
