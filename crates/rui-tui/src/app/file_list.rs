use super::*;

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::moved::MovedCodeMap;

/// Keep the historical stable input order used for equal sort keys: files are
/// visited directory-by-directory in first-seen directory order.
pub(crate) fn filtered_file_indices(
    files: &[DiffFile],
    mut include: impl FnMut(usize, &DiffFile) -> bool,
) -> Vec<usize> {
    let mut dirs_ordered = Vec::new();
    let mut dir_files: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, file) in files.iter().enumerate() {
        let directory = file_directory(&file.path);
        match dir_files.entry(directory) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                dirs_ordered.push(*entry.key());
                entry.insert(vec![index]);
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                entry.get_mut().push(index);
            }
        }
    }

    let mut indices = Vec::new();
    for directory in dirs_ordered {
        if let Some(files_in_directory) = dir_files.get(&directory) {
            indices.extend(
                files_in_directory
                    .iter()
                    .copied()
                    .filter(|&index| include(index, &files[index])),
            );
        }
    }
    indices
}

pub(crate) struct FileListOrderOptions<'a> {
    pub(crate) sort_key: FileSortKey,
    pub(crate) sort_dir: SortDir,
    pub(crate) view_mode: FileListViewMode,
    pub(crate) moved: &'a MovedCodeMap,
    pub(crate) import_edges: &'a [(usize, usize)],
    pub(crate) low_signal_indices: &'a HashSet<usize>,
}

pub(crate) fn order_file_indices(
    mut indices: Vec<usize>,
    files: &[DiffFile],
    options: FileListOrderOptions<'_>,
) -> Vec<usize> {
    let desc = options.sort_dir == SortDir::Desc;
    match options.sort_key {
        FileSortKey::Path => {
            indices.sort_by(|&a, &b| order_for_direction(files[a].path.cmp(&files[b].path), desc));
            prioritize_low_signal_indices(&mut indices, options.low_signal_indices);
        }
        FileSortKey::Changes => {
            indices.sort_by(|&a, &b| {
                order_for_direction(files[a].change_count().cmp(&files[b].change_count()), desc)
            });
            prioritize_low_signal_indices(&mut indices, options.low_signal_indices);
        }
        FileSortKey::Category => {
            let mut category_order = vec![0; files.len()];
            for &index in &indices {
                category_order[index] = file_category(files, index).sort_order();
            }
            indices.sort_by(|&a, &b| {
                order_for_direction(
                    category_order[a]
                        .cmp(&category_order[b])
                        .then_with(|| files[a].path.cmp(&files[b].path)),
                    desc,
                )
            });
            prioritize_low_signal_indices(&mut indices, options.low_signal_indices);
        }
        FileSortKey::Deps => {
            indices = if options.low_signal_indices.is_empty() {
                crate::related::order_related_files(
                    &indices,
                    files,
                    options.moved,
                    options.import_edges,
                    desc,
                )
            } else {
                crate::related::order_related_files_with_low_signal(
                    &indices,
                    files,
                    options.moved,
                    options.import_edges,
                    options.low_signal_indices,
                    desc,
                )
            };
        }
    }

    if options.view_mode == FileListViewMode::Categories {
        indices = group_category_language_indices(indices, files);
    }

    indices
}

fn order_for_direction(ordering: std::cmp::Ordering, desc: bool) -> std::cmp::Ordering {
    if desc { ordering.reverse() } else { ordering }
}

fn prioritize_low_signal_indices(indices: &mut [usize], low_signal: &HashSet<usize>) {
    // `sort_by_key` is stable, so the selected sort's order is preserved within
    // the regular and low-signal partitions.
    indices.sort_by_key(|index| low_signal.contains(index));
}

fn group_category_language_indices(indices: Vec<usize>, files: &[DiffFile]) -> Vec<usize> {
    let count = indices.len();
    let mut groups: [BTreeMap<&str, Vec<usize>>; 4] = std::array::from_fn(|_| BTreeMap::new());
    let mut language_by_extension: HashMap<&str, &str> = HashMap::new();
    for index in indices {
        let category = ReviewFileCategory::from_file(&files[index]);
        let category_index = match category {
            ReviewFileCategory::Implementation => 0,
            ReviewFileCategory::Tests => 1,
            ReviewFileCategory::GitHub => 2,
            ReviewFileCategory::Other => 3,
        };
        let path = files[index].path.as_str();
        let extension = path.rsplit('.').next().unwrap_or("");
        let language = if let Some(&language) = language_by_extension.get(extension) {
            language
        } else if let Some(syntax) = syntax_set().find_syntax_by_extension(extension) {
            let language = syntax.name.as_str();
            language_by_extension.insert(extension, language);
            language
        } else {
            find_syntax(path, syntax_set()).name.as_str()
        };
        groups[category_index]
            .entry(language)
            .or_default()
            .push(index);
    }
    let mut result = Vec::with_capacity(count);
    for category in groups {
        for (_, indices) in category {
            result.extend(indices);
        }
    }
    result
}

fn file_category(files: &[DiffFile], index: usize) -> FileCategory {
    FileCategory::from_file(&files[index])
}

fn file_directory(path: &str) -> &str {
    path.rsplit_once('/')
        .map(|(directory, _)| directory)
        .unwrap_or("")
}

fn directory_names(files: &[DiffFile]) -> HashSet<&str> {
    files
        .iter()
        .map(|file| file_directory(&file.path))
        .collect()
}

fn show_directory_headers(directories: &HashSet<&str>) -> bool {
    directories.len() >= 2 || (directories.len() == 1 && !directories.contains(""))
}

fn sorted_collapsed_directories(
    collapsed_dirs: &HashSet<String>,
    directories: &HashSet<&str>,
) -> Vec<String> {
    let mut result: Vec<String> = collapsed_dirs
        .iter()
        .filter(|directory| directories.contains(directory.as_str()))
        .cloned()
        .collect();
    result.sort();
    result
}

impl App {
    pub(crate) fn cached_file_list_layout(&self) -> (Rc<Vec<FileListLayoutItem>>, bool) {
        let visible_indices = self.visible_files();
        {
            let cache = self.cached_file_list_layout.borrow();
            if let Some(ref c) = *cache
                && c.file_version == self.versions.files()
                && c.collapsed_version == self.versions.collapsed()
                && c.view_mode == self.file_list_view_mode
                && Rc::ptr_eq(&c.visible_files, &visible_indices)
            {
                return (Rc::clone(&c.layout), c.show_dir_headers);
            }
        }

        let category_view = self.file_list_view_mode == FileListViewMode::Categories;
        let categories = category_view.then(|| self.review_file_categories());
        let (layout, show_dir_headers) =
            self.build_file_list_layout(&visible_indices, categories.as_deref().map(Vec::as_slice));
        let layout = Rc::new(layout);
        *self.cached_file_list_layout.borrow_mut() = Some(FileListLayoutCache {
            file_version: self.versions.files(),
            collapsed_version: self.versions.collapsed(),
            view_mode: self.file_list_view_mode,
            visible_files: visible_indices,
            show_dir_headers,
            layout: Rc::clone(&layout),
        });
        (layout, show_dir_headers)
    }

    #[cfg(test)]
    pub(crate) fn file_list_layout(&self) -> Vec<FileListLayoutItem> {
        self.cached_file_list_layout().0.as_ref().clone()
    }

    #[cfg(test)]
    pub(crate) fn file_list_layout_with_categories(
        &self,
        categories: Option<&[ReviewFileCategory]>,
    ) -> Vec<FileListLayoutItem> {
        let visible_indices = self.visible_files();
        self.build_file_list_layout(&visible_indices, categories).0
    }

    fn build_file_list_layout(
        &self,
        visible_indices: &[usize],
        categories: Option<&[ReviewFileCategory]>,
    ) -> (Vec<FileListLayoutItem>, bool) {
        let files = self.diff_files();
        let directories = directory_names(files);
        let show_headers = show_directory_headers(&directories);
        let category_view = self.file_list_view_mode == FileListViewMode::Categories;
        let collapsed_dirs = sorted_collapsed_directories(self.collapsed_dirs(), &directories);

        let mut layout = Vec::new();
        let mut emitted_dirs = HashSet::new();

        if category_view {
            for directory in &collapsed_dirs {
                layout.push(FileListLayoutItem::Directory {
                    path: directory.clone(),
                    collapsed: true,
                    category: None,
                });
                emitted_dirs.insert(directory.clone());
            }
        }

        let mut last_dir: Option<&str> = None;
        let mut last_category: Option<ReviewFileCategory> = None;
        let mut last_language: Option<&str> = None;
        let mut language_by_extension: HashMap<&str, &str> = HashMap::new();
        for &index in visible_indices.iter() {
            let category = category_view.then(|| {
                categories.map_or_else(|| self.review_file_category(index), |values| values[index])
            });
            if let Some(category) = category
                && last_category != Some(category)
            {
                layout.push(FileListLayoutItem::Category(category));
                last_category = Some(category);
                last_language = None;
                last_dir = None;
            }

            if category_view {
                let path = files[index].path.as_str();
                let extension = path.rsplit('.').next().unwrap_or("");
                let language = if let Some(&language) = language_by_extension.get(extension) {
                    language
                } else if let Some(syntax) = syntax_set().find_syntax_by_extension(extension) {
                    let language = syntax.name.as_str();
                    language_by_extension.insert(extension, language);
                    language
                } else {
                    find_syntax(path, syntax_set()).name.as_str()
                };
                if last_language != Some(language) {
                    layout.push(FileListLayoutItem::Language(language));
                    last_language = Some(language);
                }
            }

            let directory = file_directory(&files[index].path);
            if show_headers && last_dir != Some(directory) {
                let collapsed_before: Vec<String> = collapsed_dirs
                    .iter()
                    .filter(|candidate| !emitted_dirs.contains(candidate.as_str()))
                    .filter(|candidate| {
                        last_dir.is_none_or(|last| candidate.as_str() > last)
                            && candidate.as_str() < directory
                    })
                    .cloned()
                    .collect();
                for candidate in collapsed_before {
                    layout.push(FileListLayoutItem::Directory {
                        path: candidate.clone(),
                        collapsed: true,
                        category,
                    });
                    emitted_dirs.insert(candidate);
                }

                layout.push(FileListLayoutItem::Directory {
                    path: directory.to_string(),
                    collapsed: false,
                    category,
                });
                emitted_dirs.insert(directory.to_string());
                last_dir = Some(directory);
            }

            layout.push(FileListLayoutItem::File(index));
        }

        if show_headers {
            for directory in collapsed_dirs {
                if emitted_dirs.contains(&directory) {
                    continue;
                }
                layout.push(FileListLayoutItem::Directory {
                    path: directory.clone(),
                    collapsed: true,
                    category: None,
                });
            }
        }

        (layout, show_headers)
    }

    pub fn file_list_nav_items(&self) -> Vec<FileListNavItem> {
        let mut items = Vec::new();
        if self.has_conversation_entry() {
            items.push(FileListNavItem::Conversation);
        }

        let (layout, _) = self.cached_file_list_layout();
        items.extend(layout.iter().filter_map(|item| match item {
            FileListLayoutItem::Category(_) | FileListLayoutItem::Language(_) => None,
            FileListLayoutItem::Directory {
                path,
                collapsed,
                category,
            } if *collapsed || category.is_none() => Some(FileListNavItem::Directory(path.clone())),
            FileListLayoutItem::Directory { .. } => None,
            FileListLayoutItem::File(index) => Some(FileListNavItem::File(*index)),
        }));
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtering_keeps_first_seen_directory_order() {
        let files = vec![
            DiffFile::from_status("b/first.rs", "modified"),
            DiffFile::from_status("a/first.rs", "modified"),
            DiffFile::from_status("b/second.rs", "modified"),
            DiffFile::from_status("a/second.rs", "modified"),
        ];

        assert_eq!(
            filtered_file_indices(&files, |index, _| index != 1),
            vec![0, 2, 3]
        );
    }

    #[test]
    fn review_file_categories_reuse_results_until_files_change() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![DiffFile::from_status("src/main.rs", "modified")]);

        let categories = app.review_file_categories();
        assert_eq!(categories.as_ref(), &[ReviewFileCategory::Implementation]);
        assert!(std::rc::Rc::ptr_eq(
            &categories,
            &app.review_file_categories()
        ));

        app.set_diff_files_for_test(vec![DiffFile::from_status("tests/main.rs", "modified")]);
        assert_eq!(
            app.review_file_categories().as_ref(),
            &[ReviewFileCategory::Tests]
        );
    }

    #[test]
    #[ignore = "manual file list benchmark"]
    fn measure_file_list_stages() {
        use std::hint::black_box;
        use std::time::Instant;

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(
            (0..2_000)
                .map(|i| DiffFile::from_status(&format!("src/file_{i:04}.rs"), "modified"))
                .collect(),
        );
        let files = app.diff_files();
        let indices = filtered_file_indices(files, |_, _| true);
        let categories: Vec<_> = (0..files.len())
            .map(|i| app.review_file_category(i))
            .collect();
        app.visible_files();

        fn measure(name: &str, mut run: impl FnMut()) {
            let mut samples = Vec::new();
            for _ in 0..30 {
                let start = Instant::now();
                run();
                samples.push(start.elapsed());
            }
            samples.sort();
            eprintln!("{name}: {:?}", samples[samples.len() / 2]);
        }
        measure("filter", || {
            black_box(filtered_file_indices(files, |_, _| true));
        });
        let moved = MovedCodeMap::empty();
        let low_signal = HashSet::new();
        for sort_key in [
            FileSortKey::Path,
            FileSortKey::Changes,
            FileSortKey::Category,
            FileSortKey::Deps,
        ] {
            measure(&format!("{sort_key:?} sort"), || {
                black_box(order_file_indices(
                    indices.clone(),
                    files,
                    FileListOrderOptions {
                        sort_key,
                        sort_dir: SortDir::Asc,
                        view_mode: FileListViewMode::Flat,
                        moved: &moved,
                        import_edges: &[],
                        low_signal_indices: &low_signal,
                    },
                ));
            });
        }
        measure("category + language", || {
            black_box(group_category_language_indices(indices.clone(), files));
        });
        measure("category lookup", || {
            black_box(
                indices
                    .iter()
                    .map(|&i| ReviewFileCategory::from_file(&files[i]))
                    .collect::<Vec<_>>(),
            );
        });
        measure("language lookup", || {
            let mut language_by_extension = HashMap::new();
            for &index in &indices {
                let path = files[index].path.as_str();
                let extension = path.rsplit('.').next().unwrap_or("");
                let language = if let Some(&language) = language_by_extension.get(extension) {
                    language
                } else if let Some(syntax) = syntax_set().find_syntax_by_extension(extension) {
                    let language = syntax.name.as_str();
                    language_by_extension.insert(extension, language);
                    language
                } else {
                    find_syntax(path, syntax_set()).name.as_str()
                };
                black_box(language);
            }
        });
        measure("layout", || {
            black_box(app.file_list_layout_with_categories(Some(&categories)));
        });
    }

    #[test]
    fn layout_language_headers_match_each_file_syntax() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_status("src/first.rs", "modified"),
            DiffFile::from_status("src/second.rs", "modified"),
            DiffFile::from_status("src/app.ts", "modified"),
            DiffFile::from_status("Dockerfile", "modified"),
        ]);

        let mut language = None;
        for row in app.file_list_layout() {
            match row {
                FileListLayoutItem::Language(name) => language = Some(name),
                FileListLayoutItem::File(index) => {
                    let expected = find_syntax(&app.diff_files()[index].path, syntax_set());
                    assert_eq!(language, Some(expected.name.as_str()));
                }
                _ => {}
            }
        }
    }

    #[test]
    fn category_language_grouping_preserves_the_existing_order_within_each_language() {
        let files = vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("src/b.ts", "modified"),
            DiffFile::from_status("src/c.rs", "modified"),
            DiffFile::from_status("src/d.ts", "modified"),
        ];
        let indices = group_category_language_indices(vec![2, 3, 0, 1], &files);

        assert_eq!(indices, vec![2, 0, 3, 1]);
    }

    #[test]
    fn category_view_keeps_low_signal_files_after_regular_files() {
        let files = vec![
            DiffFile::from_status("src/dependency.ts", "modified"),
            DiffFile::from_status("src/importer.ts", "modified"),
        ];
        let low_signal = HashSet::from([0]);

        for sort_key in [
            FileSortKey::Path,
            FileSortKey::Changes,
            FileSortKey::Category,
            FileSortKey::Deps,
        ] {
            for sort_dir in [SortDir::Asc, SortDir::Desc] {
                let indices = order_file_indices(
                    vec![0, 1],
                    &files,
                    FileListOrderOptions {
                        sort_key,
                        sort_dir,
                        view_mode: FileListViewMode::Categories,
                        moved: &MovedCodeMap::empty(),
                        import_edges: &[],
                        low_signal_indices: &low_signal,
                    },
                );

                assert_eq!(indices, vec![1, 0], "{sort_key:?} {sort_dir:?}");
            }
        }
    }

    #[test]
    fn category_view_keeps_dependency_order_when_either_file_is_low_signal() {
        let files = vec![
            DiffFile::from_status("src/dependency.ts", "modified"),
            DiffFile::from_status("src/importer.ts", "modified"),
        ];
        for low_signal_index in [0, 1] {
            for (sort_dir, expected) in [(SortDir::Asc, vec![0, 1]), (SortDir::Desc, vec![1, 0])] {
                let indices = order_file_indices(
                    vec![0, 1],
                    &files,
                    FileListOrderOptions {
                        sort_key: FileSortKey::Deps,
                        sort_dir,
                        view_mode: FileListViewMode::Categories,
                        moved: &MovedCodeMap::empty(),
                        import_edges: &[(1, 0)],
                        low_signal_indices: &HashSet::from([low_signal_index]),
                    },
                );

                assert_eq!(
                    indices, expected,
                    "low-signal file {low_signal_index}, {sort_dir:?}"
                );
            }
        }
    }

    #[test]
    fn cached_file_list_layout_reuses_rc_until_inputs_change() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![
            DiffFile::from_status("src/a.rs", "modified"),
            DiffFile::from_status("tests/b.rs", "modified"),
        ]);

        let (first, show_headers) = app.cached_file_list_layout();
        let (second, _) = app.cached_file_list_layout();
        assert!(show_headers);
        assert!(std::rc::Rc::ptr_eq(&first, &second));

        app.collapsed_dirs.insert("src".to_string());
        app.versions.bump_collapsed();
        let (after_collapse, _) = app.cached_file_list_layout();
        assert!(!std::rc::Rc::ptr_eq(&first, &after_collapse));

        app.file_list_view_mode = FileListViewMode::Flat;
        let (after_mode, _) = app.cached_file_list_layout();
        assert!(!std::rc::Rc::ptr_eq(&after_collapse, &after_mode));
    }
}
