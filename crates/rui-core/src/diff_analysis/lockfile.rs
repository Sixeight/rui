use super::{DiffHunk, DiffLine};

#[derive(Debug, Clone)]
pub struct LockFileSummary {
    pub updates: Vec<PackageUpdate>,
    pub added: Vec<PackageInfo>,
    pub removed: Vec<PackageInfo>,
}

impl LockFileSummary {
    /// Total number of display lines this summary will occupy.
    pub fn display_line_count(&self) -> usize {
        let mut count = 0;
        // Header line: "Lock file summary"
        count += 1;
        if !self.updates.is_empty() {
            count += self.updates.len();
        }
        if !self.added.is_empty() {
            count += self.added.len();
        }
        if !self.removed.is_empty() {
            count += self.removed.len();
        }
        // Blank separator line
        count += 1;
        count
    }
}

#[derive(Debug, Clone)]
pub struct PackageInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone)]
pub struct PackageUpdate {
    pub name: String,
    pub from: String,
    pub to: String,
    pub change_type: VersionChange,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VersionChange {
    Major,
    Minor,
    Patch,
    Other,
}

impl VersionChange {
    pub fn label(&self) -> &str {
        match self {
            VersionChange::Major => "MAJOR",
            VersionChange::Minor => "minor",
            VersionChange::Patch => "patch",
            VersionChange::Other => "",
        }
    }
}

pub fn is_lock_file(path: &str) -> bool {
    let basename = path.rsplit('/').next().unwrap_or(path);
    matches!(
        basename,
        "Cargo.lock"
            | "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "Gemfile.lock"
            | "poetry.lock"
            | "go.sum"
            | "composer.lock"
    )
}

pub fn summarize_lock_file(path: &str, hunks: &[DiffHunk]) -> Option<LockFileSummary> {
    let basename = path.rsplit('/').next().unwrap_or(path);
    match basename {
        "Cargo.lock" => summarize_cargo_lock(hunks),
        "package-lock.json" => summarize_package_lock(hunks),
        "go.sum" => summarize_go_sum(hunks),
        _ => None,
    }
}

fn summarize_cargo_lock(hunks: &[DiffHunk]) -> Option<LockFileSummary> {
    let mut removed_pkgs: Vec<(String, String)> = Vec::new();
    let mut added_pkgs: Vec<(String, String)> = Vec::new();

    for hunk in hunks {
        let mut cur_removed_name: Option<String> = None;
        let mut cur_added_name: Option<String> = None;
        for line in &hunk.lines {
            match line {
                DiffLine::Removed(s) => {
                    let s = s.trim();
                    if let Some(name) = s.strip_prefix("name = ") {
                        cur_removed_name = Some(name.trim_matches('"').to_string());
                    } else if let Some(ver) = s.strip_prefix("version = ")
                        && let Some(name) = cur_removed_name.take()
                    {
                        removed_pkgs.push((name, ver.trim_matches('"').to_string()));
                    }
                }
                DiffLine::Added(s) => {
                    let s = s.trim();
                    if let Some(name) = s.strip_prefix("name = ") {
                        cur_added_name = Some(name.trim_matches('"').to_string());
                    } else if let Some(ver) = s.strip_prefix("version = ")
                        && let Some(name) = cur_added_name.take()
                    {
                        added_pkgs.push((name, ver.trim_matches('"').to_string()));
                    }
                }
                DiffLine::Context(s) => {
                    let name = s
                        .trim()
                        .strip_prefix("name = ")
                        .map(|name| name.trim_matches('"'));
                    cur_removed_name = name.map(str::to_string);
                    cur_added_name = name.map(str::to_string);
                }
                DiffLine::Header(_) => {
                    cur_removed_name = None;
                    cur_added_name = None;
                }
            }
        }
    }

    // Match updates (same name in both added and removed)
    let mut updates = Vec::new();
    let mut pure_added = Vec::new();
    let mut pure_removed = Vec::new();

    for (name, new_ver) in &added_pkgs {
        if let Some(pos) = removed_pkgs.iter().position(|(n, _)| n == name) {
            let (_, old_ver) = removed_pkgs.remove(pos);
            updates.push(PackageUpdate {
                name: name.clone(),
                from: old_ver.clone(),
                to: new_ver.clone(),
                change_type: detect_version_change(&old_ver, new_ver),
            });
        } else {
            pure_added.push(PackageInfo {
                name: name.clone(),
                version: new_ver.clone(),
            });
        }
    }
    for (name, ver) in removed_pkgs {
        pure_removed.push(PackageInfo { name, version: ver });
    }

    updates.sort_by(|a, b| a.name.cmp(&b.name));
    pure_added.sort_by(|a, b| a.name.cmp(&b.name));
    pure_removed.sort_by(|a, b| a.name.cmp(&b.name));

    if updates.is_empty() && pure_added.is_empty() && pure_removed.is_empty() {
        return None;
    }

    Some(LockFileSummary {
        updates,
        added: pure_added,
        removed: pure_removed,
    })
}

fn summarize_package_lock(hunks: &[DiffHunk]) -> Option<LockFileSummary> {
    use std::collections::HashMap;

    let mut removed_map: HashMap<String, String> = HashMap::new();
    let mut added_map: HashMap<String, String> = HashMap::new();

    for hunk in hunks {
        for line in &hunk.lines {
            match line {
                DiffLine::Removed(s) => {
                    if let Some((name, ver)) = parse_json_kv(s) {
                        removed_map.insert(name, ver);
                    }
                }
                DiffLine::Added(s) => {
                    if let Some((name, ver)) = parse_json_kv(s) {
                        added_map.insert(name, ver);
                    }
                }
                _ => {}
            }
        }
    }

    let mut updates = Vec::new();
    let mut pure_added = Vec::new();
    let mut pure_removed = Vec::new();

    for (name, new_ver) in &added_map {
        if let Some(old_ver) = removed_map.remove(name) {
            if old_ver != *new_ver {
                let change_type = detect_version_change(&old_ver, new_ver);
                updates.push(PackageUpdate {
                    name: name.clone(),
                    from: old_ver,
                    to: new_ver.clone(),
                    change_type,
                });
            }
        } else {
            pure_added.push(PackageInfo {
                name: name.clone(),
                version: new_ver.clone(),
            });
        }
    }
    for (name, ver) in removed_map {
        pure_removed.push(PackageInfo { name, version: ver });
    }

    updates.sort_by(|a, b| a.name.cmp(&b.name));
    pure_added.sort_by(|a, b| a.name.cmp(&b.name));
    pure_removed.sort_by(|a, b| a.name.cmp(&b.name));

    if updates.is_empty() && pure_added.is_empty() && pure_removed.is_empty() {
        return None;
    }

    Some(LockFileSummary {
        updates,
        added: pure_added,
        removed: pure_removed,
    })
}

/// Parse a JSON key-value pair like `"package-name": "^1.2.3"` from a diff line.
/// Returns (name, version) if it looks like a dependency entry.
fn parse_json_kv(s: &str) -> Option<(String, String)> {
    let trimmed = s.trim();
    // Must start with a quoted key: "key": "value"
    if !trimmed.starts_with('"') {
        return None;
    }
    let after_open = &trimmed[1..];
    let end_key = after_open.find('"')?;
    let key = &after_open[..end_key];

    // Skip non-package keys
    if matches!(
        key,
        "name" | "version" | "resolved" | "integrity" | "requires" | "dev"
    ) {
        return None;
    }

    // Find colon separator then the value
    let rest = &after_open[end_key + 1..];
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(':')?;
    let rest = rest.trim_start();

    // Value must be a quoted string
    let rest = rest.strip_prefix('"')?;
    // Strip leading semver prefix chars
    let rest = rest.trim_start_matches(['^', '~']);
    let end_val = rest.find('"')?;
    let val = &rest[..end_val];

    Some((key.to_string(), val.to_string()))
}

fn detect_version_change(from: &str, to: &str) -> VersionChange {
    let from_parts: Vec<&str> = from.split('.').collect();
    let to_parts: Vec<&str> = to.split('.').collect();
    if from_parts.len() < 3 || to_parts.len() < 3 {
        return VersionChange::Other;
    }
    if from_parts[0] != to_parts[0] {
        VersionChange::Major
    } else if from_parts[1] != to_parts[1] {
        VersionChange::Minor
    } else {
        VersionChange::Patch
    }
}

/// Summarize go.sum diffs.
///
/// Lines look like:
///   `module/path v1.2.3 h1:checksum`
///   `module/path v1.2.3/go.mod h1:checksum`
/// We ignore `/go.mod` pseudo-entries and track module@version pairs.
fn summarize_go_sum(hunks: &[DiffHunk]) -> Option<LockFileSummary> {
    use std::collections::HashMap;

    let mut removed: HashMap<String, String> = HashMap::new();
    let mut added: HashMap<String, String> = HashMap::new();

    for hunk in hunks {
        for line in &hunk.lines {
            let (is_added, content) = match line {
                DiffLine::Removed(s) => (false, s.as_str()),
                DiffLine::Added(s) => (true, s.as_str()),
                _ => continue,
            };
            let Some((name, ver)) = parse_go_sum_entry(content) else {
                continue;
            };
            if is_added {
                added.insert(name, ver);
            } else {
                removed.insert(name, ver);
            }
        }
    }

    let mut updates = Vec::new();
    let mut pure_added = Vec::new();
    let mut pure_removed = Vec::new();

    for (name, new_ver) in &added {
        if let Some(old_ver) = removed.remove(name) {
            if old_ver != *new_ver {
                let change_type = detect_version_change(&old_ver, new_ver);
                updates.push(PackageUpdate {
                    name: name.clone(),
                    from: old_ver,
                    to: new_ver.clone(),
                    change_type,
                });
            }
        } else {
            pure_added.push(PackageInfo {
                name: name.clone(),
                version: new_ver.clone(),
            });
        }
    }
    for (name, ver) in removed {
        pure_removed.push(PackageInfo { name, version: ver });
    }

    updates.sort_by(|a, b| a.name.cmp(&b.name));
    pure_added.sort_by(|a, b| a.name.cmp(&b.name));
    pure_removed.sort_by(|a, b| a.name.cmp(&b.name));

    if updates.is_empty() && pure_added.is_empty() && pure_removed.is_empty() {
        return None;
    }

    Some(LockFileSummary {
        updates,
        added: pure_added,
        removed: pure_removed,
    })
}

fn parse_go_sum_entry(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    let mut parts = trimmed.split_whitespace();
    let module = parts.next()?;
    let version_raw = parts.next()?;
    // Skip go.mod hash lines; the plain version line is enough.
    if version_raw.ends_with("/go.mod") {
        return None;
    }
    let version = version_raw.trim_start_matches('v').to_string();
    if module.is_empty() || version.is_empty() {
        return None;
    }
    Some((module.to_string(), version))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunk(lines: Vec<DiffLine>) -> DiffHunk {
        DiffHunk {
            header: "@@ -1 +1 @@".to_string(),
            lines,
        }
    }

    #[test]
    fn summarize_go_sum_detects_updates_and_additions() {
        let hunks = vec![hunk(vec![
            DiffLine::Removed("github.com/foo/bar v1.2.3 h1:aaa".to_string()),
            DiffLine::Removed("github.com/foo/bar v1.2.3/go.mod h1:bbb".to_string()),
            DiffLine::Added("github.com/foo/bar v1.3.0 h1:ccc".to_string()),
            DiffLine::Added("github.com/foo/bar v1.3.0/go.mod h1:ddd".to_string()),
            DiffLine::Added("github.com/new/pkg v0.1.0 h1:eee".to_string()),
        ])];

        let summary = summarize_lock_file("go.sum", &hunks).unwrap();
        assert_eq!(summary.updates.len(), 1);
        assert_eq!(summary.updates[0].name, "github.com/foo/bar");
        assert_eq!(summary.updates[0].from, "1.2.3");
        assert_eq!(summary.updates[0].to, "1.3.0");
        assert_eq!(summary.updates[0].change_type, VersionChange::Minor);
        assert_eq!(summary.added.len(), 1);
        assert_eq!(summary.added[0].name, "github.com/new/pkg");
        assert!(summary.removed.is_empty());
    }

    #[test]
    fn summarize_cargo_lock_uses_unchanged_package_name_for_version_update() {
        let hunks = vec![hunk(vec![
            DiffLine::Context("[[package]]".to_string()),
            DiffLine::Context("name = \"serde\"".to_string()),
            DiffLine::Removed("version = \"1.0.0\"".to_string()),
            DiffLine::Added("version = \"2.0.0\"".to_string()),
        ])];
        let summary = summarize_lock_file("Cargo.lock", &hunks).unwrap();
        assert_eq!(summary.updates.len(), 1);
        assert_eq!(summary.updates[0].name, "serde");
        assert_eq!(summary.updates[0].from, "1.0.0");
        assert_eq!(summary.updates[0].to, "2.0.0");
        assert_eq!(summary.updates[0].change_type, VersionChange::Major);
    }

    #[test]
    fn parse_go_sum_entry_skips_gomod_lines() {
        assert!(parse_go_sum_entry("mod v1.0.0/go.mod h1:x").is_none());
        assert_eq!(
            parse_go_sum_entry("mod v1.0.0 h1:x"),
            Some(("mod".to_string(), "1.0.0".to_string()))
        );
    }
}
