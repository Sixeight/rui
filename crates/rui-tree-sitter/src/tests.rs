use crate::builtins::scope_kinds_for_path;
use crate::imports::expand_rust_use_paths;
use crate::*;
use rui_core::types::{DiffFile, DiffHunk};

fn detect_language(path: &str) -> Option<tree_sitter::Language> {
    LanguageRegistry::with_builtins()
        .language(path)
        .map(|c| c.language.clone())
}
fn compute_breadcrumb(source: &str, line: usize, path: &str) -> Option<ScopePath> {
    LanguageRegistry::with_builtins()
        .scopes(path, source, &[line])
        .remove(0)
}
fn compute_file_breadcrumbs(hunks: &[DiffHunk], path: &str, source: &str) -> Vec<Option<String>> {
    rui_core::pipeline::breadcrumb::compute_file_breadcrumbs(
        hunks,
        path,
        source,
        &LanguageRegistry::with_builtins(),
    )
}
fn extract_imports_from_source(path: &str, source: &str) -> Vec<String> {
    LanguageRegistry::with_builtins().imports(path, source)
}
fn make_file(path: &str, patch: &str) -> DiffFile {
    DiffFile::from_patch(path, patch, "modified")
}
fn import_dependency_edges(
    files: &[DiffFile],
    root: Option<&std::path::Path>,
) -> Vec<(usize, usize)> {
    rui_core::related::import_dependency_edges_with_analyzer(
        files,
        root,
        Some(&LanguageRegistry::with_builtins()),
    )
}

#[test]
fn test_detect_language_rs() {
    assert!(detect_language("src/main.rs").is_some());
}

#[test]
fn test_detect_language_ts() {
    assert!(detect_language("app/index.ts").is_some());
    assert!(detect_language("app/component.tsx").is_some());
}

#[test]
fn test_detect_language_unknown() {
    assert!(detect_language("README.md").is_none());
    assert!(detect_language("data.txt").is_none());
}

#[test]
fn test_rust_fn_breadcrumb() {
    let source = "fn foo() {\n    let x = 1;\n}\n";
    let bc = compute_breadcrumb(source, 2, "test.rs").unwrap();
    assert_eq!(bc.display(), "fn foo");
}

#[test]
fn test_rust_impl_fn_breadcrumb() {
    let source = "struct Foo;\nimpl Foo {\n    fn bar() {\n        let x = 1;\n    }\n}\n";
    let bc = compute_breadcrumb(source, 4, "test.rs").unwrap();
    assert_eq!(bc.display(), "impl Foo > fn bar");
}

#[test]
fn test_rust_nested_mod() {
    let source = "mod a {\n    fn b() {\n        let x = 1;\n    }\n}\n";
    let bc = compute_breadcrumb(source, 3, "test.rs").unwrap();
    assert_eq!(bc.display(), "mod a > fn b");
}

#[test]
fn test_rust_no_scope() {
    let source = "use std::io;\n\nlet x = 1;\n";
    let bc = compute_breadcrumb(source, 1, "test.rs");
    assert!(bc.is_none());
}

#[test]
fn test_rust_parse_error() {
    let source = "fn { invalid rust code @@@ }}}";
    // Should not panic
    let _ = compute_breadcrumb(source, 1, "test.rs");
}

#[test]
fn test_line_zero() {
    let source = "fn foo() {}";
    assert!(compute_breadcrumb(source, 0, "test.rs").is_none());
}

#[test]
fn test_typescript_class_method() {
    let source = "class Foo {\n  bar() {\n    return 1;\n  }\n}\n";
    let bc = compute_breadcrumb(source, 3, "test.ts").unwrap();
    assert_eq!(bc.display(), "class Foo > method bar");
}

#[test]
fn test_python_class_method() {
    let source = "class Foo:\n    def bar(self):\n        pass\n";
    let bc = compute_breadcrumb(source, 3, "test.py").unwrap();
    assert_eq!(bc.display(), "class Foo > fn bar");
}

#[test]
fn test_go_function() {
    let source = "package main\n\nfunc Handle() {\n    x := 1\n}\n";
    let bc = compute_breadcrumb(source, 4, "test.go").unwrap();
    assert_eq!(bc.display(), "fn Handle");
}

#[test]
fn test_rust_closure_shows_enclosing_fn() {
    let source = "fn outer() {\n    let f = |x| {\n        x + 1\n    };\n}\n";
    let bc = compute_breadcrumb(source, 3, "test.rs").unwrap();
    // Closure has no name, so only the enclosing fn should appear
    assert_eq!(bc.display(), "fn outer");
}

#[test]
fn scope_kinds_for_path_is_language_specific() {
    assert!(scope_kinds_for_path("a.rs").contains(&"function_item"));
    assert!(!scope_kinds_for_path("a.rs").contains(&"function_definition"));
    assert!(scope_kinds_for_path("a.py").contains(&"function_definition"));
    assert!(!scope_kinds_for_path("a.py").contains(&"function_item"));
    assert!(scope_kinds_for_path("a.go").contains(&"method_declaration"));
    assert!(!scope_kinds_for_path("a.go").contains(&"impl_item"));
}

#[test]
fn test_compute_file_breadcrumbs() {
    // Line  1: fn foo() {
    // Line  2:     let x = 1;
    // Line  3: }
    // Line  4:
    // Line  5: impl Baz {
    // Line  6:     fn qux() {
    // Line  7:         let z = 3;
    // Line  8:     }
    // Line  9: }
    let hunks = vec![
        DiffHunk {
            header: "@@ -1,3 +1,4 @@ fn old".to_string(),
            lines: vec![],
        },
        DiffHunk {
            header: "@@ -5,3 +7,4 @@ fn old2".to_string(),
            lines: vec![],
        },
    ];
    let source = "fn foo() {\n    let x = 1;\n}\n\nimpl Baz {\n    fn qux() {\n        let z = 3;\n    }\n}\n";
    let bcs = compute_file_breadcrumbs(&hunks, "test.rs", source);
    assert_eq!(bcs.len(), 2);
    assert_eq!(bcs[0].as_deref(), Some("fn foo"));
    // new_start=7 → line 7 is inside impl Baz > fn qux body
    assert_eq!(bcs[1].as_deref(), Some("impl Baz > fn qux"));
}

#[test]
fn test_compute_file_breadcrumbs_omits_function_complexity() {
    let hunks = vec![DiffHunk {
        header: "@@ -6,1 +6,1 @@".to_string(),
        lines: vec![],
    }];
    let source = "fn complex(a: bool, b: bool, c: bool, d: bool) {\n    if a {\n        if b {\n            if c {\n                if d {\n                    work();\n                }\n            }\n        }\n    }\n}\n";

    let breadcrumbs = compute_file_breadcrumbs(&hunks, "test.rs", source);

    assert_eq!(breadcrumbs, vec![Some("fn complex".to_string())]);
}

#[test]
fn test_compute_file_breadcrumbs_uses_outer_function_for_nested_closure() {
    let hunks = vec![DiffHunk {
        header: "@@ -7,1 +7,1 @@".to_string(),
        lines: vec![],
    }];
    let source = "fn outer() {\n    let closure = |a: bool, b: bool, c: bool, d: bool| {\n        if a {\n            if b {\n                if c {\n                    if d {\n                        work();\n                    }\n                }\n            }\n        }\n    };\n    closure(true, true, true, true);\n}\n";

    let breadcrumbs = compute_file_breadcrumbs(&hunks, "test.rs", source);

    assert_eq!(breadcrumbs, vec![Some("fn outer".to_string())]);
}

#[test]
fn test_compute_file_breadcrumbs_unsupported_lang() {
    let hunks = vec![DiffHunk {
        header: "@@ -1,3 +1,4 @@".to_string(),
        lines: vec![],
    }];
    let bcs = compute_file_breadcrumbs(&hunks, "test.txt", "hello world");
    assert_eq!(bcs.len(), 1);
    assert!(bcs[0].is_none());
}
#[test]
fn language_aliases_preserve_breadcrumb_outputs() {
    let cases = [
        (
            "rs",
            "impl Thing {\n fn run() {\n  action();\n }\n}\n",
            "impl Thing > fn run",
        ),
        (
            "ts",
            "class Thing {\n run() {\n  action();\n }\n}\n",
            "class Thing > method run",
        ),
        (
            "tsx",
            "class Thing {\n run() {\n  action();\n }\n}\n",
            "class Thing > method run",
        ),
        (
            "js",
            "class Thing {\n run() {\n  action();\n }\n}\n",
            "class Thing > method run",
        ),
        (
            "jsx",
            "class Thing {\n run() {\n  action();\n }\n}\n",
            "class Thing > method run",
        ),
        (
            "mjs",
            "class Thing {\n run() {\n  action();\n }\n}\n",
            "class Thing > method run",
        ),
        (
            "cjs",
            "class Thing {\n run() {\n  action();\n }\n}\n",
            "class Thing > method run",
        ),
        (
            "py",
            "class Thing:\n def run(self):\n  action()\n",
            "class Thing > fn run",
        ),
        ("go", "package main\nfunc Run() {\n action()\n}\n", "fn Run"),
    ];
    for (ext, source, expected) in cases {
        let path = format!("sample.{ext}");
        assert_eq!(
            compute_breadcrumb(source, 3, &path).unwrap().display(),
            expected,
            "{ext}"
        );
    }
}

#[test]
fn expand_rust_use_paths_handles_grouped_imports() {
    let paths = expand_rust_use_paths("use crate::helper::{run, stop};");
    assert!(paths.iter().any(|p| p == "crate::helper"));
    assert!(paths.iter().any(|p| p == "crate"));
}

#[test]
fn treesitter_links_rust_import_not_present_in_diff_hunk() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("app.rs"),
        "use crate::helper::run;\n\nfn main() {\n    run();\n}\n",
    )
    .unwrap();
    std::fs::write(src.join("helper.rs"), "pub fn run() {}\n").unwrap();

    // Diff hunks intentionally omit the import line. Symbol edges still
    // connect the changed call to the unique changed definition; tree-sitter
    // additionally sees the full-source import.
    let importer = make_file("src/app.rs", "@@ -3,1 +3,2 @@\n fn main() {\n+    run();\n");
    let helper = make_file(
        "src/helper.rs",
        "@@ -1,1 +1,2 @@\n context\n+pub fn run() {}\n",
    );
    let other = make_file(
        "src/other.rs",
        "@@ -1,1 +1,2 @@\n context\n+pub fn noop() {}\n",
    );
    std::fs::write(src.join("other.rs"), "pub fn noop() {}\n").unwrap();

    let files = [importer, helper, other];
    let heuristic_only = import_dependency_edges(&files, None);
    assert!(
        heuristic_only.contains(&(0, 1)),
        "symbol references should link the unique definition; got {heuristic_only:?}"
    );

    let with_ts = import_dependency_edges(&files, Some(temp.path()));
    assert!(
        with_ts.contains(&(0, 1)),
        "tree-sitter should link app→helper from full source; got {with_ts:?}"
    );
    assert!(
        !with_ts.iter().any(|&(a, b)| a == 2 || b == 2),
        "other.rs should stay unlinked; got {with_ts:?}"
    );
}

#[test]
fn treesitter_resolves_ts_relative_import_from_worktree() {
    let temp = tempfile::tempdir().unwrap();
    let ui = temp.path().join("src/ui");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::write(
        ui.join("list.ts"),
        "import { format } from \"./format\";\n\nexport const row = format();\n",
    )
    .unwrap();
    std::fs::write(
        ui.join("format.ts"),
        "export function format() { return 1; }\n",
    )
    .unwrap();

    let importer = make_file(
        "src/ui/list.ts",
        "@@ -3,1 +3,2 @@\n export const row = format();\n+// touch\n",
    );
    let format = make_file(
        "src/ui/format.ts",
        "@@ -1,1 +1,2 @@\n context\n+export function format() { return 1; }\n",
    );

    let files = [importer, format];
    assert!(
        import_dependency_edges(&files, None).contains(&(0, 1)),
        "symbol references should link the unique definition"
    );
    assert!(
        import_dependency_edges(&files, Some(temp.path())).contains(&(0, 1)),
        "tree-sitter should resolve ./format"
    );
}

#[test]
fn language_aliases_preserve_source_imports() {
    let cases = [
        (
            "rs",
            "use crate::helper::{run, stop};",
            vec!["crate", "crate::helper"],
        ),
        (
            "ts",
            "import { run } from './helper'; export { value } from './value';",
            vec!["./helper", "./value"],
        ),
        (
            "tsx",
            "import { run } from './helper'; export { value } from './value';",
            vec!["./helper", "./value"],
        ),
        ("js", "const run = require('./helper');", vec!["./helper"]),
        ("jsx", "import { run } from './helper';", vec!["./helper"]),
        ("mjs", "export { run } from './helper';", vec!["./helper"]),
        ("cjs", "const run = require('./helper');", vec!["./helper"]),
        (
            "go",
            "package main\nimport \"example/helper\"",
            vec!["example/helper"],
        ),
        (
            "py",
            "import helper\nfrom package import value",
            vec!["helper", "package"],
        ),
        ("txt", "import helper", vec![]),
    ];
    for (ext, source, expected) in cases {
        assert_eq!(
            extract_imports_from_source(&format!("sample.{ext}"), source),
            expected,
            "{ext}"
        );
    }
}

#[test]
fn control_context_captures_enclosing_branches_inside_function() {
    let rust = "fn process(ready: bool, event: Event) {\n    if ready {\n        match event {\n            Event::Run => {\n                execute();\n            }\n        }\n    }\n}\n";
    let reg = LanguageRegistry::with_builtins();
    let ctx = reg.control_context("src/lib.rs", rust, &[2, 5]);
    // Line 2 is the `if ready {` header itself, so it shouldn't repeat itself.
    assert!(ctx[0].is_empty());
    assert_eq!(ctx[1], vec!["if ready", "match event", "Event::Run =>"]);

    let py = "def handle(items):\n    for item in items:\n        if item.active:\n            send(item)\n";
    let py_ctx = reg.control_context("app.py", py, &[4]);
    assert_eq!(py_ctx[0], vec!["for item in items", "if item.active"]);
}

#[test]
fn compute_file_breadcrumbs_uses_first_added_line_across_function_boundary() {
    let source =
        "fn before() {\n    old();\n}\n\nfn target() {\n    existing();\n    added_call();\n}\n";
    let hunks = vec![DiffHunk {
        header: "@@ -3,4 +3,5 @@".to_string(),
        lines: vec![
            rui_core::types::DiffLine::Context("}".into()),
            rui_core::types::DiffLine::Context("".into()),
            rui_core::types::DiffLine::Context("fn target() {".into()),
            rui_core::types::DiffLine::Context("    existing();".into()),
            rui_core::types::DiffLine::Added("    added_call();".into()),
        ],
    }];
    let bcs = compute_file_breadcrumbs(&hunks, "test.rs", source);
    assert_eq!(bcs, vec![Some("fn target".to_string())]);
}

#[test]
fn file_symbols_rust_extracts_owners_scopes_and_local_shadowing() {
    use rui_core::source::{SymbolDefScope, SymbolUsageRole};

    let source = r#"
struct Foo {
    target: usize,
}
impl Foo {
    pub fn new() -> Self {
        Self { target: 0 }
    }
    pub fn render(
        &self,
    ) {
        self.render();
    }
}
fn caller(target: usize) {
    // target comment
    let s = "target";
    let _ = Foo::new();
    let _ = target;
    let _ = real_free();
}
"#;
    let reg = LanguageRegistry::with_builtins();
    let analysis = reg.file_symbols("src/a.rs", source).unwrap();

    let new_def = analysis
        .definitions
        .iter()
        .find(|d| d.name == "new")
        .unwrap();
    assert_eq!(new_def.scope, SymbolDefScope::Associated);
    assert_eq!(new_def.owner.as_deref(), Some("Foo"));

    let render_def = analysis
        .definitions
        .iter()
        .find(|d| d.name == "render")
        .unwrap();
    assert_eq!(render_def.scope, SymbolDefScope::Method);
    assert_eq!(render_def.owner.as_deref(), Some("Foo"));

    // Comment, string, struct field declaration, struct field initializer, and param decl are excluded.
    let target_usages: Vec<_> = analysis
        .usages
        .iter()
        .filter(|u| u.name == "target")
        .collect();
    assert_eq!(target_usages.len(), 1);
    assert!(
        target_usages[0].is_locally_bound,
        "parameter `target` shadows global symbols"
    );

    let real_free = analysis
        .usages
        .iter()
        .find(|u| u.name == "real_free")
        .unwrap();
    assert_eq!(real_free.role, SymbolUsageRole::Bare { is_call: true });
    assert!(!real_free.is_locally_bound);

    let foo_new = analysis.usages.iter().find(|u| u.name == "new").unwrap();
    assert_eq!(
        foo_new.role,
        SymbolUsageRole::PathQualified { is_call: true }
    );
    assert_eq!(foo_new.qualifier.as_deref(), Some("Foo"));

    let self_render = analysis.usages.iter().find(|u| u.name == "render").unwrap();
    assert_eq!(self_render.role, SymbolUsageRole::Member { is_call: true });
    assert_eq!(self_render.qualifier.as_deref(), Some("self"));
    assert_eq!(self_render.enclosing_owner.as_deref(), Some("Foo"));
}

#[test]
fn file_symbols_ts_go_python_ignore_non_references_and_track_local_bindings() {
    use rui_core::source::SymbolDefScope;

    let reg = LanguageRegistry::with_builtins();

    // TypeScript: object literal key, local const, method owner
    let ts = r#"
class View {
  render() {
    this.render();
  }
}
function run(target: string) {
  const local = { target: 1, msg: `hello ${target} fake` };
  return helper(target);
}
"#;
    let ts_analysis = reg.file_symbols("app/view.ts", ts).unwrap();
    let render_def = ts_analysis
        .definitions
        .iter()
        .find(|d| d.name == "render")
        .unwrap();
    assert_eq!(render_def.scope, SymbolDefScope::Method);
    assert_eq!(render_def.owner.as_deref(), Some("View"));
    assert!(
        !ts_analysis.definitions.iter().any(|d| d.name == "local"),
        "local const inside function must not be indexed as a definition"
    );
    assert!(
        ts_analysis
            .usages
            .iter()
            .filter(|u| u.name == "target")
            .all(|u| u.is_locally_bound)
    );
    assert!(!ts_analysis.usages.iter().any(|u| u.name == "fake"));

    // Go: receiver owner and struct field key exclusion
    let go = r#"
package app
func (s *Server) Serve() {
    s.Serve()
    _ = Config{Target: 1}
}
"#;
    let go_analysis = reg.file_symbols("app/server.go", go).unwrap();
    let serve_def = go_analysis
        .definitions
        .iter()
        .find(|d| d.name == "Serve")
        .unwrap();
    assert_eq!(serve_def.scope, SymbolDefScope::Method);
    assert_eq!(serve_def.owner.as_deref(), Some("Server"));
    assert!(!go_analysis.usages.iter().any(|u| u.name == "Target"));
    let serve_call = go_analysis
        .usages
        .iter()
        .find(|u| u.name == "Serve")
        .unwrap();
    assert_eq!(serve_call.enclosing_owner.as_deref(), Some("Server"));

    // Python: keyword arg name excluded, parameter shadowed
    let py = r#"
class Worker:
    def run(self, target):
        self.run(target=target)
        return helper(target)
"#;
    let py_analysis = reg.file_symbols("app/worker.py", py).unwrap();
    let run_def = py_analysis
        .definitions
        .iter()
        .find(|d| d.name == "run")
        .unwrap();
    assert_eq!(run_def.scope, SymbolDefScope::Method);
    assert_eq!(run_def.owner.as_deref(), Some("Worker"));
    let py_targets: Vec<_> = py_analysis
        .usages
        .iter()
        .filter(|u| u.name == "target")
        .collect();
    assert_eq!(
        py_targets.len(),
        2,
        "keyword arg label `target=` is excluded"
    );
    assert!(py_targets.iter().all(|u| u.is_locally_bound));
}
