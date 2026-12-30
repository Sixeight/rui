use rui_core::source::SourceAnalyzer;
use rui_tree_sitter::LanguageRegistry;

#[test]
fn empty_registry_preserves_rows_and_has_no_import_edges() {
    let registry = LanguageRegistry::default();
    assert_eq!(
        registry.scopes("unknown.lang", "fn run() {}", &[0, 1, 3]),
        vec![None; 3]
    );
    assert!(registry.imports("unknown.lang", "use helper;").is_empty());
    assert!(
        registry
            .resolve_imports(&["a.lang", "b.lang"], &[])
            .is_empty()
    );
}

#[cfg(feature = "rust")]
#[test]
fn custom_extension_registers_scopes_imports_and_module_resolution() {
    use rui_core::pipeline::{
        default_pipeline::run_annotation_breadcrumbs, model::PipelineContext,
    };
    use rui_core::types::{DiffFile, DiffHunk};
    use rui_tree_sitter::{LanguageConfig, ScopeRule};
    use std::sync::Arc;

    fn extract(node: tree_sitter::Node<'_>, source: &[u8], imports: &mut Vec<String>) {
        if node.kind() == "use_declaration"
            && let Some(path) = node
                .child_by_field_name("argument")
                .and_then(|n| n.utf8_text(source).ok())
        {
            imports.push(path.to_owned());
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            extract(child, source, imports);
        }
    }
    fn resolve(_: &str, specifier: &str, paths: &[&str]) -> Option<usize> {
        let target = format!("modules/{specifier}.flow");
        paths.iter().position(|path| *path == target)
    }
    fn config(label: &str) -> LanguageConfig {
        let mut config = LanguageConfig::new(tree_sitter_rust::LANGUAGE.into());
        config.scopes = vec![ScopeRule::new("function_item", label, &["name"])];
        config.imports = extract;
        config.resolve_import = Some(resolve);
        config
    }

    let mut registry = LanguageRegistry::default();
    registry.register(&["flow"], config("task"));
    registry.register(&["flow"], config("handler"));
    let source = "use toolkit;\nfn action() {\n run();\n}\n";
    assert_eq!(
        registry.scopes("main.flow", source, &[3])[0]
            .as_ref()
            .unwrap()
            .display(),
        "handler action"
    );
    assert_eq!(registry.imports("main.flow", source), vec!["toolkit"]);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.flow"), source).unwrap();
    std::fs::create_dir_all(dir.path().join("modules")).unwrap();
    std::fs::write(dir.path().join("modules/toolkit.flow"), "").unwrap();
    let files = [
        DiffFile::from_patch("main.flow", "@@ -3 +3 @@\n // touch", "modified"),
        DiffFile::from_patch("modules/toolkit.flow", "@@ -1 +1 @@\n // touch", "modified"),
    ];
    assert!(rui_core::related::import_dependency_edges(&files, Some(dir.path())).is_empty());
    assert_eq!(
        rui_core::related::import_dependency_edges_with_analyzer(
            &files,
            Some(dir.path()),
            Some(&registry)
        ),
        vec![(0, 1)]
    );
    let ctx = PipelineContext::with_source_analyzer(Arc::new(registry));
    let hunks = [DiffHunk {
        header: "@@ -3 +3 @@".into(),
        lines: vec![],
    }];
    assert_eq!(
        run_annotation_breadcrumbs(&hunks, "main.flow", Some(dir.path()), &ctx).unwrap(),
        vec![Some("handler action".into())]
    );
    let mut names = LanguageRegistry::default();
    names.register(&["flow"], config("extension"));
    names.register_file_names(&["Buildfile", "main.flow"], config("file"));
    assert_eq!(
        names.scopes("nested/Buildfile", source, &[3])[0]
            .as_ref()
            .unwrap()
            .display(),
        "file action"
    );
    assert_eq!(
        names.scopes("nested/main.flow", source, &[3])[0]
            .as_ref()
            .unwrap()
            .display(),
        "file action"
    );
    names.register_file_names(&["Buildfile"], config("override"));
    assert_eq!(
        names.scopes("Buildfile", source, &[3])[0]
            .as_ref()
            .unwrap()
            .display(),
        "override action"
    );
    let imports = names.imports("nested/Buildfile", source);
    assert_eq!(imports, vec!["toolkit"]);
    assert_eq!(
        names.resolve_imports(
            &["nested/Buildfile", "modules/toolkit.flow"],
            &[rui_core::source::FileImports {
                file_index: 0,
                imports
            }]
        ),
        vec![(0, 1)]
    );
}

#[cfg(feature = "rust")]
#[test]
fn custom_extension_registers_symbol_extractor() {
    use rui_core::source::{FileSymbolAnalysis, SourceSymbolDef, SymbolDefScope};
    use rui_tree_sitter::LanguageConfig;

    fn extract_fns(root: tree_sitter::Node<'_>, source: &[u8]) -> FileSymbolAnalysis {
        fn walk(node: tree_sitter::Node<'_>, source: &[u8], defs: &mut Vec<SourceSymbolDef>) {
            if node.kind() == "function_item"
                && let Some(name) = node
                    .child_by_field_name("name")
                    .and_then(|n| n.utf8_text(source).ok())
            {
                defs.push(SourceSymbolDef {
                    line: node.start_position().row as u64 + 1,
                    name: name.to_owned(),
                    kind: "fn",
                    scope: SymbolDefScope::TopLevel,
                    owner: None,
                    trait_name: None,
                    is_file_private: false,
                    owner_is_trait: false,
                });
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk(child, source, defs);
            }
        }

        let mut definitions = Vec::new();
        walk(root, source, &mut definitions);
        FileSymbolAnalysis {
            definitions,
            usages: Vec::new(),
        }
    }

    let mut config = LanguageConfig::new(tree_sitter_rust::LANGUAGE.into());
    config.symbols = Some(extract_fns);

    let mut registry = LanguageRegistry::default();
    registry.register(&["flow"], config);

    let analysis = registry
        .file_symbols("main.flow", "fn handle_event() {}\n")
        .expect("registered symbol extractor should run");
    assert_eq!(analysis.definitions.len(), 1);
    assert_eq!(analysis.definitions[0].name, "handle_event");
    assert!(
        registry
            .file_symbols("other.unknown", "fn x() {}")
            .is_none()
    );
}
