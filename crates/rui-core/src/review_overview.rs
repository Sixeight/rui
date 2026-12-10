//! Structural change overview and per-file relation helpers for human code review.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::definition::build_symbol_outline;
use crate::moved::MovedCodeMap;
use crate::pipeline::density::file_signal;
use crate::pipeline::substitution::PrSubstitutions;
use crate::related::{counterpart_file_index, related_file_clusters};
use crate::types::{DiffFile, DiffLine, filter_whitespace_hunks};

const MAX_OVERVIEW_SYMBOLS: usize = 5;
const MAX_MAP_PACKAGES: usize = 4;
const MAX_PACKAGE_SYMBOLS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewSymbol {
    pub file_index: usize,
    pub diff_idx: usize,
    pub kind: &'static str,
    pub name: String,
    pub signature: String,
    pub path: String,
    pub fan_in: usize,
}

/// One package/directory node in the visual Change Map tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeMapPackage {
    /// Directory label relative to `ReviewOverview::shared_root_prefix` (e.g. `"domain/item"`).
    pub package: String,
    /// Most impactful file in this package.
    pub lead_file_index: usize,
    /// Basename of `lead_file_index` (e.g. `"update_item.go"`).
    pub lead_file_name: String,
    /// Additional non-generated files in this package beyond the lead file.
    pub other_file_count: usize,
    /// Highest-priority non-lead file in this package, when `other_file_count > 0`.
    pub first_other_file_index: Option<usize>,
    /// Total added lines across files in this package.
    pub added: usize,
    /// Total removed lines across files in this package.
    pub removed: usize,
    /// Top changed symbols belonging to the lead file.
    pub symbols: Vec<OverviewSymbol>,
    /// Other PR packages imported/referenced by files in this package.
    pub uses_packages: Vec<String>,
    /// Other PR packages that import/reference files in this package.
    pub used_by_packages: Vec<String>,
    /// Other PR packages connected by cross-file moved code.
    pub moved_with_packages: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewOverview {
    pub substantive_files: usize,
    pub mechanical_files: usize,
    pub low_signal_files: usize,
    pub generated_files: usize,
    pub renames: Vec<(String, String)>,
    pub key_symbols: Vec<OverviewSymbol>,
    pub total_key_symbols: usize,
    pub clusters: Vec<Vec<usize>>,
    /// Common leading directory path stripped from `packages` when deep enough to reduce noise.
    pub shared_root_prefix: Option<String>,
    /// Package-level change map ordered from core/dependency layers to caller layers.
    pub packages: Vec<ChangeMapPackage>,
    /// Total number of packages before truncating `packages` to `MAX_MAP_PACKAGES`.
    pub total_packages: usize,
    /// Number of distinct files participating in multi-file dependency/moved clusters.
    pub linked_file_count: usize,
}

impl ReviewOverview {
    pub fn total_files(&self) -> usize {
        self.substantive_files
            + self.mechanical_files
            + self.low_signal_files
            + self.generated_files
    }

    pub fn is_empty(&self) -> bool {
        self.total_files() == 0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileRelations {
    pub depends_on: Vec<usize>,
    pub used_by: Vec<usize>,
    pub moved_with: Vec<usize>,
    pub counterpart: Option<usize>,
}

impl FileRelations {
    pub fn is_empty(&self) -> bool {
        self.depends_on.is_empty()
            && self.used_by.is_empty()
            && self.moved_with.is_empty()
            && self.counterpart.is_none()
    }
}

fn is_whitespace_only_file(file: &DiffFile) -> bool {
    if file.generated || file.truncated || file.change_count() == 0 {
        return false;
    }
    let filtered = filter_whitespace_hunks(&file.hunks);
    filtered
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .all(|line| !matches!(line, DiffLine::Added(_) | DiffLine::Removed(_)))
}

fn file_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn file_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Longest common directory prefix across candidate files that shortens paths
/// while keeping at least one meaningful package segment per directory.
fn compute_shared_root_prefix(files: &[DiffFile], indices: &[usize]) -> Option<String> {
    let dir_parts: Vec<Vec<&str>> = indices
        .iter()
        .filter_map(|&idx| files.get(idx))
        .map(|f| {
            let dir = file_dir(&f.path);
            if dir.is_empty() {
                Vec::new()
            } else {
                dir.split('/').collect()
            }
        })
        .collect();
    if dir_parts.is_empty() || dir_parts.iter().any(Vec::is_empty) {
        return None;
    }

    let first = &dir_parts[0];
    let mut common_len = first.len();
    for parts in dir_parts.iter().skip(1) {
        common_len = common_len.min(parts.len());
        for i in 0..common_len {
            if first[i] != parts[i] {
                common_len = i;
                break;
            }
        }
    }

    // Never strip the entire directory of a file: keep at least the final
    // segment as the package label.
    let min_dir_len = dir_parts.iter().map(Vec::len).min().unwrap_or(0);
    if common_len >= min_dir_len {
        common_len = min_dir_len.saturating_sub(1);
    }

    // Only lift a shared prefix when it saves at least 2 segments (e.g.
    // `services/catalog/...` or `crates/foo`) so short prefixes like `src/`
    // stay attached to package names naturally.
    if common_len < 2 {
        return None;
    }
    Some(first[..common_len].join("/"))
}

fn package_label_for_path(path: &str, shared_root: Option<&str>) -> String {
    let dir = file_dir(path);
    if dir.is_empty() {
        return ".".to_string();
    }
    if let Some(prefix) = shared_root
        && let Some(stripped) = dir.strip_prefix(prefix).and_then(|s| s.strip_prefix('/'))
        && !stripped.is_empty()
    {
        return stripped.to_string();
    }
    dir.to_string()
}

fn build_change_map_packages(
    files: &[DiffFile],
    moved_code: &MovedCodeMap,
    import_edges: &[(usize, usize)],
    all_symbols: &[OverviewSymbol],
    ignore_whitespace: bool,
) -> (Option<String>, Vec<ChangeMapPackage>, usize) {
    let mut candidate_indices: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, file)| !file.generated && !file.is_test)
        .map(|(idx, _)| idx)
        .collect();
    if candidate_indices.is_empty() {
        candidate_indices = files
            .iter()
            .enumerate()
            .filter(|(_, file)| !file.generated)
            .map(|(idx, _)| idx)
            .collect();
    }
    if candidate_indices.is_empty() {
        return (None, Vec::new(), 0);
    }

    let shared_root = compute_shared_root_prefix(files, &candidate_indices);
    let candidate_set: HashSet<usize> = candidate_indices.iter().copied().collect();

    let mut file_to_pkg: HashMap<usize, String> = HashMap::new();
    let mut pkg_files: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for &idx in &candidate_indices {
        let pkg = package_label_for_path(&files[idx].path, shared_root.as_deref());
        file_to_pkg.insert(idx, pkg.clone());
        pkg_files.entry(pkg).or_default().push(idx);
    }
    let total_packages = pkg_files.len();

    let mut symbols_by_file: HashMap<usize, Vec<&OverviewSymbol>> = HashMap::new();
    for sym in all_symbols {
        symbols_by_file.entry(sym.file_index).or_default().push(sym);
    }

    let mut pkg_uses: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut pkg_used_by: HashMap<String, BTreeSet<String>> = HashMap::new();
    for &(importer, dependency) in import_edges {
        if !candidate_set.contains(&importer) || !candidate_set.contains(&dependency) {
            continue;
        }
        let Some(imp_pkg) = file_to_pkg.get(&importer) else {
            continue;
        };
        let Some(dep_pkg) = file_to_pkg.get(&dependency) else {
            continue;
        };
        if imp_pkg == dep_pkg {
            continue;
        }
        pkg_uses
            .entry(imp_pkg.clone())
            .or_default()
            .insert(dep_pkg.clone());
        pkg_used_by
            .entry(dep_pkg.clone())
            .or_default()
            .insert(imp_pkg.clone());
    }

    let moved_view = moved_code.for_whitespace_mode(ignore_whitespace);
    let mut pkg_moved: HashMap<String, BTreeSet<String>> = HashMap::new();
    for &idx in &candidate_indices {
        let Some(src_pkg) = file_to_pkg.get(&idx) else {
            continue;
        };
        for block in moved_view.blocks_in_file(idx) {
            if let Some(dst_pkg) = file_to_pkg.get(&block.partner_file_index)
                && dst_pkg != src_pkg
            {
                pkg_moved
                    .entry(src_pkg.clone())
                    .or_default()
                    .insert(dst_pkg.clone());
            }
        }
    }

    // Build per-package summary and score for ordering.
    struct PkgEntry {
        data: ChangeMapPackage,
        max_fan_in: usize,
        change_volume: usize,
    }

    let mut entries: HashMap<String, PkgEntry> = HashMap::new();
    for (pkg, member_files) in &pkg_files {
        let mut added = 0usize;
        let mut removed = 0usize;
        let mut max_fan_in = 0usize;
        for &idx in member_files {
            added += files[idx].added_count();
            removed += files[idx].removed_count();
            if let Some(syms) = symbols_by_file.get(&idx) {
                for sym in syms {
                    max_fan_in = max_fan_in.max(sym.fan_in);
                }
            }
        }

        // Rank files in this package: highest symbol fan_in, then symbol count, then change volume, then path.
        let mut ranked_files = member_files.clone();
        ranked_files.sort_by(|&a, &b| {
            let a_syms = symbols_by_file.get(&a).map_or(0, Vec::len);
            let b_syms = symbols_by_file.get(&b).map_or(0, Vec::len);
            let a_fan = symbols_by_file
                .get(&a)
                .and_then(|s| s.iter().map(|x| x.fan_in).max())
                .unwrap_or(0);
            let b_fan = symbols_by_file
                .get(&b)
                .and_then(|s| s.iter().map(|x| x.fan_in).max())
                .unwrap_or(0);
            b_fan
                .cmp(&a_fan)
                .then_with(|| b_syms.cmp(&a_syms))
                .then_with(|| files[b].change_count().cmp(&files[a].change_count()))
                .then_with(|| files[a].path.cmp(&files[b].path))
        });
        let lead_file_index = *ranked_files.first().expect("package has at least one file");
        let first_other_file_index = ranked_files.get(1).copied();

        let mut lead_symbols: Vec<OverviewSymbol> = symbols_by_file
            .get(&lead_file_index)
            .map(|syms| {
                syms.iter()
                    .take(MAX_PACKAGE_SYMBOLS)
                    .map(|sym| (*sym).clone())
                    .collect()
            })
            .unwrap_or_default();
        // Sort lead file's symbols by fan_in desc (already roughly ordered, keep deterministic).
        lead_symbols.sort_by(|a, b| b.fan_in.cmp(&a.fan_in).then_with(|| a.name.cmp(&b.name)));

        let uses_packages: Vec<String> = pkg_uses
            .get(pkg)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        let used_by_packages: Vec<String> = pkg_used_by
            .get(pkg)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        let moved_with_packages: Vec<String> = pkg_moved
            .get(pkg)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();

        entries.insert(
            pkg.clone(),
            PkgEntry {
                data: ChangeMapPackage {
                    package: pkg.clone(),
                    lead_file_index,
                    lead_file_name: file_basename(&files[lead_file_index].path).to_string(),
                    other_file_count: member_files.len().saturating_sub(1),
                    first_other_file_index,
                    added,
                    removed,
                    symbols: lead_symbols,
                    uses_packages,
                    used_by_packages,
                    moved_with_packages,
                },
                max_fan_in,
                change_volume: added + removed,
            },
        );
    }

    // Topological ordering over packages: dependency packages first, then dependents.
    let priority_cmp = |a: &String, b: &String| {
        let ea = &entries[a];
        let eb = &entries[b];
        let a_has_syms = !ea.data.symbols.is_empty();
        let b_has_syms = !eb.data.symbols.is_empty();
        b_has_syms
            .cmp(&a_has_syms)
            .then_with(|| {
                eb.data
                    .used_by_packages
                    .len()
                    .cmp(&ea.data.used_by_packages.len())
            })
            .then_with(|| eb.max_fan_in.cmp(&ea.max_fan_in))
            .then_with(|| eb.change_volume.cmp(&ea.change_volume))
            .then_with(|| a.cmp(b))
    };

    let mut indegree: HashMap<String, usize> = entries.keys().map(|k| (k.clone(), 0)).collect();
    for (importer, deps) in &pkg_uses {
        if let Some(deg) = indegree.get_mut(importer) {
            *deg += deps.len();
        }
    }
    let mut ready: Vec<String> = indegree
        .iter()
        .filter(|(_, deg)| **deg == 0)
        .map(|(pkg, _)| pkg.clone())
        .collect();
    ready.sort_by(&priority_cmp);

    let mut ordered_names = Vec::with_capacity(entries.len());
    while !ready.is_empty() {
        let pkg = ready.remove(0);
        ordered_names.push(pkg.clone());
        if let Some(dependents) = pkg_used_by.get(&pkg) {
            for dep in dependents {
                if let Some(deg) = indegree.get_mut(dep) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        let pos = ready
                            .binary_search_by(|x| priority_cmp(x, dep))
                            .unwrap_or_else(|p| p);
                        ready.insert(pos, dep.clone());
                    }
                }
            }
        }
    }

    if ordered_names.len() < entries.len() {
        let seen: HashSet<&String> = ordered_names.iter().collect();
        let mut rest: Vec<String> = entries
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        rest.sort_by(&priority_cmp);
        ordered_names.extend(rest);
    }

    let packages = ordered_names
        .into_iter()
        .take(MAX_MAP_PACKAGES)
        .filter_map(|name| entries.remove(&name).map(|e| e.data))
        .collect();

    (shared_root, packages, total_packages)
}

pub fn build_review_overview(
    files: &[DiffFile],
    moved_code: &MovedCodeMap,
    pr_substitutions: &PrSubstitutions,
    import_edges: &[(usize, usize)],
    ignore_whitespace: bool,
) -> ReviewOverview {
    let mut overview = ReviewOverview::default();
    if files.is_empty() {
        return overview;
    }

    for (index, file) in files.iter().enumerate() {
        if file.generated {
            overview.generated_files += 1;
            continue;
        }
        let signal = file_signal(file, index, moved_code, pr_substitutions, ignore_whitespace);
        if signal.is_low_signal() || is_whitespace_only_file(file) {
            overview.low_signal_files += 1;
        } else if signal.is_mechanical() {
            overview.mechanical_files += 1;
        } else {
            overview.substantive_files += 1;
        }
    }

    overview.renames = pr_substitutions
        .pairs()
        .map(|(old, new)| (old.to_string(), new.to_string()))
        .collect();

    let outline = build_symbol_outline(files, ignore_whitespace);
    let non_test_symbols: Vec<_> = outline
        .iter()
        .filter(|item| {
            files
                .get(item.file_index)
                .is_some_and(|file| !file.is_test && !file.generated)
        })
        .collect();
    let chosen = if non_test_symbols.is_empty() {
        outline.iter().collect::<Vec<_>>()
    } else {
        non_test_symbols
    };
    let all_overview_symbols: Vec<OverviewSymbol> = chosen
        .into_iter()
        .filter_map(|item| {
            let path = files.get(item.file_index)?.path.clone();
            Some(OverviewSymbol {
                file_index: item.file_index,
                diff_idx: item.diff_idx,
                kind: item.kind,
                name: item.name.clone(),
                signature: item.signature.clone(),
                path,
                fan_in: item.fan_in,
            })
        })
        .collect();
    overview.total_key_symbols = all_overview_symbols.len();
    overview.key_symbols = all_overview_symbols
        .iter()
        .take(MAX_OVERVIEW_SYMBOLS)
        .cloned()
        .collect();

    overview.clusters = related_file_clusters(files, moved_code, import_edges);
    overview.linked_file_count = overview
        .clusters
        .iter()
        .flat_map(|c| c.iter().copied())
        .collect::<HashSet<_>>()
        .len();

    let (shared_root, packages, total_packages) = build_change_map_packages(
        files,
        moved_code,
        import_edges,
        &all_overview_symbols,
        ignore_whitespace,
    );
    overview.shared_root_prefix = shared_root;
    overview.packages = packages;
    overview.total_packages = total_packages;

    overview
}

pub fn build_file_relations(
    file_index: usize,
    files: &[DiffFile],
    moved_code: &MovedCodeMap,
    import_edges: &[(usize, usize)],
    candidate_indices: &[usize],
    ignore_whitespace: bool,
) -> FileRelations {
    let mut relations = FileRelations::default();
    if file_index >= files.len() {
        return relations;
    }

    let mut depends_on: Vec<usize> = import_edges
        .iter()
        .filter_map(|&(importer, dependency)| {
            (importer == file_index && dependency < files.len() && dependency != file_index)
                .then_some(dependency)
        })
        .collect();
    depends_on.sort_by(|&a, &b| files[a].path.cmp(&files[b].path));
    depends_on.dedup();
    relations.depends_on = depends_on;

    let mut used_by: Vec<usize> = import_edges
        .iter()
        .filter_map(|&(importer, dependency)| {
            (dependency == file_index && importer < files.len() && importer != file_index)
                .then_some(importer)
        })
        .collect();
    used_by.sort_by(|&a, &b| files[a].path.cmp(&files[b].path));
    used_by.dedup();
    relations.used_by = used_by;

    let mut moved_with: Vec<usize> = moved_code
        .for_whitespace_mode(ignore_whitespace)
        .blocks_in_file(file_index)
        .into_iter()
        .filter_map(|block| {
            let partner = block.partner_file_index;
            (partner != file_index && partner < files.len()).then_some(partner)
        })
        .collect();
    moved_with.sort_by(|&a, &b| files[a].path.cmp(&files[b].path));
    moved_with.dedup();
    relations.moved_with = moved_with;

    relations.counterpart = counterpart_file_index(file_index, candidate_indices, files);
    relations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moved::detect_moved_code;
    use crate::pipeline::substitution::detect_pr_substitutions;
    use crate::related::import_dependency_edges;

    fn file(path: &str, patch: &str) -> DiffFile {
        DiffFile::from_patch(path, patch, "modified")
    }

    #[test]
    fn build_review_overview_classifies_files_renames_symbols_and_clusters() {
        let mut generated = file(
            "Cargo.lock",
            "@@ -1 +1 @@\n-version = \"1\"\n+version = \"2\"",
        );
        generated.generated = true;

        let files = vec![
            file(
                "src/config.rs",
                "@@ -1,3 +1,3 @@\n-pub fn load_config() -> Config {\n+pub fn read_config() -> Config {\n     Config::default()\n }",
            ),
            file(
                "src/app.rs",
                "@@ -1,4 +1,5 @@\n use crate::config;\n fn run() {\n-    let c = load_config();\n+    let c = read_config();\n+    start_server(c);\n }",
            ),
            file(
                "src/cli.rs",
                "@@ -1,3 +1,3 @@\n fn main() {\n-    let c = load_config();\n+    let c = read_config();\n }",
            ),
            file(
                "src/docs.rs",
                "@@ -1,1 +1,2 @@\n+// explain config\n use crate::config;",
            ),
            generated,
        ];
        let moved = detect_moved_code(&files, 3);
        let subs = detect_pr_substitutions(&files, false);
        let edges = import_dependency_edges(&files, None);

        let overview = build_review_overview(&files, &moved, &subs, &edges, false);

        assert_eq!(overview.substantive_files, 2); // config.rs + app.rs
        assert_eq!(overview.mechanical_files, 1); // cli.rs (rename-only)
        assert_eq!(overview.low_signal_files, 1); // docs.rs (comment-only)
        assert_eq!(overview.generated_files, 1); // Cargo.lock
        assert_eq!(
            overview.renames,
            vec![("load_config".to_string(), "read_config".to_string())]
        );
        assert!(
            overview
                .key_symbols
                .iter()
                .any(|sym| sym.name == "read_config" && sym.fan_in >= 2)
        );
        assert!(
            overview
                .clusters
                .iter()
                .any(|cluster| cluster.contains(&0) && cluster.contains(&1))
        );
    }

    #[test]
    fn build_review_overview_groups_monorepo_packages_with_shared_root_and_dependency_order() {
        let files = vec![
            file(
                "services/acme/catalog/internal/domain/item/update_item.go",
                "@@ -1,1 +1,6 @@\n+func UpdateItem() {}\n+type ItemUpdater interface{}\n+func upsertItem() {}\n",
            ),
            file(
                "services/acme/catalog/internal/handler/grpc/item_v1_update.go",
                "@@ -1,1 +1,4 @@\n+func HandleUpdate() {\n+    UpdateItem()\n+}\n",
            ),
            file(
                "services/acme/catalog/internal/handler/grpc/item_v1_error.go",
                "@@ -1,1 +1,2 @@\n+var ErrInvalidItem = errors.New(\"invalid\")\n",
            ),
        ];
        let moved = detect_moved_code(&files, 3);
        let subs = detect_pr_substitutions(&files, false);
        // handler/grpc (idx 1) depends on domain/item (idx 0)
        let edges = vec![(1, 0)];

        let overview = build_review_overview(&files, &moved, &subs, &edges, false);

        assert_eq!(
            overview.shared_root_prefix.as_deref(),
            Some("services/acme/catalog/internal")
        );
        assert_eq!(overview.total_packages, 2);
        assert_eq!(overview.packages.len(), 2);
        assert_eq!(overview.packages[0].package, "domain/item");
        assert_eq!(overview.packages[0].lead_file_name, "update_item.go");
        assert_eq!(overview.packages[0].first_other_file_index, None);
        assert_eq!(overview.packages[0].used_by_packages, vec!["handler/grpc"]);
        assert_eq!(overview.packages[0].symbols.len(), 3);
        assert_eq!(overview.packages[0].symbols[0].diff_idx, 1);

        assert_eq!(overview.packages[1].package, "handler/grpc");
        assert_eq!(overview.packages[1].lead_file_name, "item_v1_update.go");
        assert_eq!(overview.packages[1].other_file_count, 1);
        assert_eq!(overview.packages[1].first_other_file_index, Some(2));
        assert_eq!(overview.packages[1].uses_packages, vec!["domain/item"]);
    }

    #[test]
    fn build_file_relations_collects_deps_moved_and_counterpart() {
        let files = vec![
            file(
                "src/core.rs",
                "@@ -1,4 +1,4 @@\n pub fn compute() -> usize {\n-    1\n+    2\n }\n",
            ),
            file(
                "src/handler.rs",
                "@@ -1,5 +1,6 @@\n use crate::core;\n pub fn handle() -> usize {\n-    core::compute()\n+    core::compute() + 1\n }\n",
            ),
            file(
                "src/handler_test.rs",
                "@@ -1,2 +1,3 @@\n #[test]\n fn tests_handle() {\n+    assert_eq!(handle(), 3);\n }\n",
            ),
        ];
        let moved = detect_moved_code(&files, 3);
        let edges = import_dependency_edges(&files, None);
        let all = vec![0, 1, 2];

        let core_rel = build_file_relations(0, &files, &moved, &edges, &all, false);
        assert_eq!(core_rel.used_by, vec![1]);
        assert!(core_rel.depends_on.is_empty());

        let handler_rel = build_file_relations(1, &files, &moved, &edges, &all, false);
        assert_eq!(handler_rel.depends_on, vec![0]);
        assert_eq!(handler_rel.counterpart, Some(2));
    }

    #[test]
    fn build_file_relations_includes_cross_file_moved_partner() {
        let files = vec![
            file(
                "src/old.rs",
                "@@ -1,4 +1,0 @@\n-fn moved_helper() {\n-    let alpha = 1;\n-    let beta = alpha + 2;\n-}\n",
            ),
            file(
                "src/new.rs",
                "@@ -0,0 +1,4 @@\n+fn moved_helper() {\n+    let alpha = 1;\n+    let beta = alpha + 2;\n+}\n",
            ),
        ];
        let moved = detect_moved_code(&files, 3);
        let rel = build_file_relations(0, &files, &moved, &[], &[0, 1], false);
        assert_eq!(rel.moved_with, vec![1]);
    }
}
