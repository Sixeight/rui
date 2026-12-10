use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

#[cfg(feature = "rust")]
pub(crate) fn rust_imports(node: tree_sitter::Node<'_>, source: &[u8], out: &mut Vec<String>) {
    walk_imports(node, source, "rs", out);
}
#[cfg(any(feature = "javascript", feature = "typescript"))]
pub(crate) fn javascript_imports(
    node: tree_sitter::Node<'_>,
    source: &[u8],
    out: &mut Vec<String>,
) {
    walk_imports(node, source, "js", out);
}
#[cfg(feature = "go")]
pub(crate) fn go_imports(node: tree_sitter::Node<'_>, source: &[u8], out: &mut Vec<String>) {
    walk_imports(node, source, "go", out);
}
#[cfg(feature = "python")]
pub(crate) fn python_imports(node: tree_sitter::Node<'_>, source: &[u8], out: &mut Vec<String>) {
    walk_imports(node, source, "py", out);
}

pub(crate) fn build_path_index(paths: &[&str]) -> HashMap<String, usize> {
    let mut index = HashMap::new();
    for (i, file) in paths.iter().enumerate() {
        index.insert((*file).to_string(), i);
        let no_ext = strip_source_extension(file);
        index.entry(no_ext.to_string()).or_insert(i);
        if let Some(rest) = no_ext.strip_prefix("src/") {
            index.entry(rest.to_string()).or_insert(i);
            index.entry(rest.replace('/', "::")).or_insert(i);
            index
                .entry(format!("crate::{}", rest.replace('/', "::")))
                .or_insert(i);
        }
        // mod.rs / index.ts → parent directory module name
        let basename = file.rsplit('/').next().unwrap_or(file);
        if matches!(
            basename,
            "mod.rs" | "lib.rs" | "index.ts" | "index.tsx" | "index.js" | "index.jsx"
        ) && let Some(parent) = file.rsplit_once('/').map(|(d, _)| d)
        {
            index.entry(parent.to_string()).or_insert(i);
            if let Some(rest) = parent.strip_prefix("src/") {
                index.entry(rest.replace('/', "::")).or_insert(i);
                index
                    .entry(format!("crate::{}", rest.replace('/', "::")))
                    .or_insert(i);
            }
        }
    }
    index
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
fn walk_imports(node: tree_sitter::Node<'_>, source: &[u8], ext: &str, out: &mut Vec<String>) {
    match ext {
        "rs" if node.kind() == "use_declaration" => {
            if let Ok(text) = node.utf8_text(source) {
                out.extend(expand_rust_use_paths(text));
            }
        }
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs"
            if matches!(node.kind(), "import_statement" | "export_statement") =>
        {
            if let Some(src_node) = node.child_by_field_name("source")
                && let Ok(text) = src_node.utf8_text(source)
            {
                out.push(unquote(text));
            }
        }
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" if node.kind() == "call_expression" => {
            if let Some(req) = require_call_arg(node, source) {
                out.push(req);
            }
        }
        "go" if node.kind() == "import_spec" => {
            if let Some(path_node) = node.child_by_field_name("path")
                && let Ok(text) = path_node.utf8_text(source)
            {
                out.push(unquote(text));
            }
        }
        "py" if node.kind() == "import_from_statement" => {
            if let Some(module) = node.child_by_field_name("module_name")
                && let Ok(text) = module.utf8_text(source)
            {
                out.push(text.to_string());
            }
            // relative: count leading dots via children
            let mut dots = 0usize;
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if (child.kind() == "relative_import" || child.kind() == "import_prefix")
                    && let Ok(t) = child.utf8_text(source)
                {
                    dots = t.chars().filter(|&c| c == '.').count();
                }
            }
            if dots > 0
                && let Some(module) = node.child_by_field_name("module_name")
                && let Ok(text) = module.utf8_text(source)
            {
                out.push(format!("{}{text}", ".".repeat(dots)));
            } else if dots > 0 {
                out.push(".".repeat(dots));
            }
        }
        "py" if node.kind() == "import_statement" => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if matches!(child.kind(), "dotted_name" | "aliased_import")
                    && let Ok(text) = child.utf8_text(source)
                {
                    let name = text.split_whitespace().next().unwrap_or(text);
                    out.push(name.to_string());
                }
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_imports(child, source, ext, out);
    }
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
fn require_call_arg(node: tree_sitter::Node<'_>, source: &[u8]) -> Option<String> {
    let func = node.child_by_field_name("function")?;
    let name = func.utf8_text(source).ok()?;
    if name != "require" {
        return None;
    }
    let args = node.child_by_field_name("arguments")?;
    let mut cursor = args.walk();
    for child in args.children(&mut cursor) {
        if child.kind() == "string"
            && let Ok(text) = child.utf8_text(source)
        {
            return Some(unquote(text));
        }
    }
    None
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
pub(crate) fn expand_rust_use_paths(text: &str) -> Vec<String> {
    let mut s = text.trim();
    s = s.trim_start_matches("pub").trim_start();
    s = s.trim_start_matches("use").trim_start();
    s = s.trim_end_matches(';').trim();

    if let Some((path, _)) = s.split_once(" as ") {
        s = path.trim();
    }

    if let Some(idx) = s.find('{') {
        s = s[..idx].trim_end_matches(':').trim_end_matches(':').trim();
    }

    if s.is_empty() {
        return Vec::new();
    }

    let parts: Vec<&str> = s.split("::").filter(|p| !p.is_empty()).collect();
    let mut out = Vec::with_capacity(parts.len());
    for i in 1..=parts.len() {
        out.push(parts[..i].join("::"));
    }
    out
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 {
        let bytes = t.as_bytes();
        if (bytes[0] == b'"' && bytes[t.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[t.len() - 1] == b'\'')
        {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

pub(crate) fn resolve_import(
    importer_path: &str,
    import: &str,
    path_index: &HashMap<String, usize>,
) -> Option<usize> {
    if import.starts_with('.') {
        return resolve_relative(importer_path, import, path_index);
    }

    // Rust / Python module paths and TS package-like paths.
    if let Some(&idx) = path_index.get(import) {
        return Some(idx);
    }

    // `crate::foo::Bar` → try progressively shorter module paths (already expanded),
    // and also strip a final type/fn segment against src/ layout.
    if import.contains("::") {
        if let Some(rest) = import.strip_prefix("crate::") {
            let fileish = format!("src/{}", rest.replace("::", "/"));
            if let Some(idx) = lookup_fileish(&fileish, path_index) {
                return Some(idx);
            }
            // Drop last segment (item name): crate::helper::run → src/helper
            if let Some((module, _)) = rest.rsplit_once("::") {
                let fileish = format!("src/{}", module.replace("::", "/"));
                if let Some(idx) = lookup_fileish(&fileish, path_index) {
                    return Some(idx);
                }
            }
        }
        let fileish = import.replace("::", "/");
        if let Some(idx) = lookup_fileish(&fileish, path_index) {
            return Some(idx);
        }
        if let Some((module, _)) = import.rsplit_once("::")
            && let Some(idx) = lookup_fileish(&module.replace("::", "/"), path_index)
        {
            return Some(idx);
        }
    }

    // Go-style path suffix: match candidate paths ending with import
    if import.contains('/') {
        for (path, &idx) in path_index {
            if path == import || path.ends_with(import) || path.strip_suffix(".go") == Some(import)
            {
                return Some(idx);
            }
            let no_ext = strip_source_extension(path);
            if no_ext.ends_with(import) {
                return Some(idx);
            }
        }
    }

    // Bare module / stem
    if !import.contains('/') && !import.contains('.') {
        if let Some(&idx) = path_index.get(import) {
            return Some(idx);
        }
        if let Some(&idx) = path_index.get(&format!("src/{import}")) {
            return Some(idx);
        }
        if let Some(&idx) = path_index.get(&format!("crate::{import}")) {
            return Some(idx);
        }
    }

    None
}

fn lookup_fileish(fileish: &str, path_index: &HashMap<String, usize>) -> Option<usize> {
    if let Some(&idx) = path_index.get(fileish) {
        return Some(idx);
    }
    for ext in [".rs", ".ts", ".tsx", ".js", ".jsx", ".py", ".go"] {
        if let Some(&idx) = path_index.get(&format!("{fileish}{ext}")) {
            return Some(idx);
        }
    }
    for index_name in [
        "mod.rs",
        "lib.rs",
        "index.ts",
        "index.tsx",
        "index.js",
        "__init__.py",
    ] {
        if let Some(&idx) = path_index.get(&format!("{fileish}/{index_name}")) {
            return Some(idx);
        }
    }
    None
}

fn resolve_relative(
    importer_path: &str,
    import: &str,
    path_index: &HashMap<String, usize>,
) -> Option<usize> {
    let importer_dir = Path::new(importer_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let combined = importer_dir.join(import);
    let normalized = normalize_path(&combined);
    let fileish = normalized.to_string_lossy().replace('\\', "/");
    lookup_fileish(&fileish, path_index)
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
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
