use std::cell::Ref;
#[cfg(test)]
use std::path::Path;

use ratatui::text::Line;

use super::*;
use crate::types::{DiffFocus, PrPanelView};
pub(crate) use rui_core::markdown_preview::{
    MarkdownPreviewSource, is_markdown_path, resolve_markdown_preview_content,
};

/// Memoized wrap of the open markdown preview (content is stable while open).
#[derive(Debug)]
pub(crate) struct MarkdownPreviewLinesCache {
    content_hash: u64,
    width: usize,
    render_key: u64,
    lines: Vec<Line<'static>>,
    rebuilds: usize,
}

impl App {
    pub(crate) fn markdown_sections(&self, text: &str) -> Vec<crate::markdown::details::Section> {
        crate::markdown::details::sections(text, &self.markdown_details_toggled)
    }

    pub(crate) fn clear_markdown_details_rows(&self) {
        self.markdown_details_rows.borrow_mut().clear();
    }

    pub(crate) fn register_markdown_details_rows(
        &self,
        rows: std::ops::Range<usize>,
        key: crate::markdown::details::DetailsKey,
    ) {
        self.markdown_details_rows
            .borrow_mut()
            .extend(rows.map(|row| (row, key)));
    }

    pub(super) fn toggle_markdown_details_at_cursor(&mut self) -> bool {
        if self.diff_focus != DiffFocus::DiffContent
            || (!self.markdown_preview_open && self.pr_panel_view == PrPanelView::None)
        {
            return false;
        }
        let key = self
            .markdown_details_rows
            .borrow()
            .get(&self.diff_cursor)
            .copied();
        let Some(key) = key else { return false };
        self.toggle_markdown_details(key);
        true
    }

    fn toggle_markdown_details(&mut self, key: crate::markdown::details::DetailsKey) {
        if !self.markdown_details_toggled.remove(&key) {
            self.markdown_details_toggled.insert(key);
        }
        *self.markdown_preview_lines_cache.borrow_mut() = None;
        self.comment_list.detail_max_scroll_index.set(usize::MAX);
        self.versions.bump_comments();
    }

    pub(crate) fn clear_markdown_details_popup_rows(&self) {
        self.markdown_details_popup_rows.borrow_mut().clear();
    }

    pub(crate) fn register_markdown_details_popup_rows(
        &self,
        rows: std::ops::Range<usize>,
        key: crate::markdown::details::DetailsKey,
    ) {
        self.markdown_details_popup_rows
            .borrow_mut()
            .extend(rows.map(|row| (row, key)));
    }

    pub(crate) fn markdown_details_popup_has_rows(&self) -> bool {
        !self.markdown_details_popup_rows.borrow().is_empty()
    }

    pub(crate) fn set_markdown_details_popup_lines(&self, count: usize) {
        self.markdown_details_popup_lines.set(count);
    }

    pub(super) fn handle_markdown_details_popup_key(
        &mut self,
        key: crossterm::event::KeyEvent,
    ) -> bool {
        if !self.markdown_details_popup_has_rows() {
            return false;
        }
        self.comment_list.scroll = self
            .comment_list
            .scroll
            .min(self.markdown_details_popup_lines.get().saturating_sub(1));
        let row = self.comment_list.scroll;
        if key.code != crossterm::event::KeyCode::Enter
            || !key.modifiers.is_empty()
            || !self.discussion_detail_focused()
        {
            return false;
        }
        let target = self.markdown_details_popup_rows.borrow().get(&row).copied();
        let Some(target) = target else { return false };
        self.toggle_markdown_details(target);
        true
    }

    /// Close preview when the selected file is no longer the previewed path.
    pub(super) fn sync_markdown_preview_with_current_file(&mut self) {
        if !self.markdown_preview_open {
            return;
        }
        let Some(file) = self.diff_files().get(self.diff_file_index) else {
            self.close_markdown_preview();
            return;
        };
        if file.path != self.markdown_preview_path {
            self.close_markdown_preview();
        }
    }

    pub(super) fn toggle_markdown_preview(&mut self) {
        if self.pr_panel_view == PrPanelView::Conversation {
            self.description_source_visible = !self.description_source_visible;
            self.diff_focus = DiffFocus::DiffContent;
            if self.description_source_visible {
                self.set_description_body_expanded(true);
            }
            self.clear_markdown_details_rows();
            self.set_pr_panel_total_lines(0);
            self.reset_diff_scroll();
            return;
        }
        if self.markdown_preview_open {
            self.close_markdown_preview();
            return;
        }

        let Some(current_file) = self.diff_files().get(self.diff_file_index) else {
            return;
        };
        let path = current_file.path.clone();
        if !is_markdown_path(&path) {
            self.flash_message = Some((
                "Markdown preview: current file is not .md".to_string(),
                self.tick_count + 30,
            ));
            return;
        }

        let file_root = self.related_source_root();
        let head_sha = self.review.head_sha.clone();
        let content = resolve_markdown_preview_content(
            &path,
            file_root.as_deref(),
            &self.local_repo.root,
            head_sha.as_deref(),
            &self.diff_files()[self.diff_file_index],
        );

        let Some((content, source)) = content else {
            self.flash_message = Some((
                "Markdown preview: no content available".to_string(),
                self.tick_count + 30,
            ));
            return;
        };

        self.pr_panel_view = PrPanelView::None;
        self.ci_popup.open = false;
        self.markdown_preview_open = true;
        self.markdown_preview_path = path;
        self.markdown_preview_content = content;
        self.markdown_preview_source = source;
        *self.markdown_preview_lines_cache.borrow_mut() = None;
        self.diff_focus = DiffFocus::DiffContent;
        self.set_pr_panel_total_lines(0);
        self.reset_diff_scroll();
    }

    pub(super) fn close_markdown_preview(&mut self) {
        if !self.markdown_preview_open {
            return;
        }
        self.markdown_preview_open = false;
        self.markdown_preview_path.clear();
        self.markdown_preview_content.clear();
        *self.markdown_preview_lines_cache.borrow_mut() = None;
    }

    pub(crate) fn description_source_visible(&self) -> bool {
        self.description_source_visible
    }

    /// Return wrapped preview lines, rebuilding only when content or width changes.
    pub(crate) fn ensure_markdown_preview_lines(
        &self,
        width: usize,
        render_key: u64,
        build: impl FnOnce(&str) -> Vec<Line<'static>>,
    ) -> Ref<'_, [Line<'static>]> {
        let content_hash = hash_str(self.markdown_preview_content());
        let needs_rebuild = self
            .markdown_preview_lines_cache
            .borrow()
            .as_ref()
            .is_none_or(|cache| {
                cache.content_hash != content_hash
                    || cache.width != width
                    || cache.render_key != render_key
            });
        if needs_rebuild {
            let lines = build(self.markdown_preview_content());
            let rebuilds = self
                .markdown_preview_lines_cache
                .borrow()
                .as_ref()
                .map_or(1, |cache| cache.rebuilds.saturating_add(1));
            *self.markdown_preview_lines_cache.borrow_mut() = Some(MarkdownPreviewLinesCache {
                content_hash,
                width,
                render_key,
                lines,
                rebuilds,
            });
        }
        Ref::map(self.markdown_preview_lines_cache.borrow(), |cache| {
            cache
                .as_ref()
                .map(|c| c.lines.as_slice())
                .unwrap_or_default()
        })
    }

    pub(super) fn markdown_preview_row_texts(&self) -> Vec<String> {
        self.markdown_preview_lines_cache
            .borrow()
            .as_ref()
            .map(|cache| cache.lines.iter().map(|line| line.to_string()).collect())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn markdown_preview_lines_rebuilds(&self) -> usize {
        self.markdown_preview_lines_cache
            .borrow()
            .as_ref()
            .map_or(0, |cache| cache.rebuilds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::DiffFile;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tempfile::tempdir;

    #[test]
    fn comment_popup_and_activity_review_details_keep_thread_row_offsets() {
        use ratatui::{Terminal, backend::TestBackend};
        let thread = crate::types::CommentThread {
            node_id: "thread".into(), path: "README.md".into(), line: None, original_line: None,
            side: "RIGHT".into(), is_resolved: false, is_outdated: false,
            comments: vec![crate::types::ReviewComment {
                is_minimized: false, id: 2, node_id: "comment".into(), html_url: String::new(),
                review_id: Some(1), author: "alice".into(), created_at: String::new(), updated_at: String::new(),
                path: "README.md".into(), line: None, original_line: None, side: "RIGHT".into(),
                body: "prefix\n\n<details><summary>Thread fixture</summary>\n\nsecret thread body\n\n</details>".into(),
                reactions: Default::default(),
            }],
        };
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_pr_for_test(PullRequest::for_test("owner", "repo", 1));
        app.diff_comments =
            std::sync::Arc::new(HashMap::from([("README.md".into(), vec![thread.clone()])]));
        app.comment_list.open = true;
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let render = |terminal: &mut Terminal<TestBackend>, app: &App| {
            terminal
                .draw(|frame| crate::ui::review_view::draw(frame, app))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        let closed = render(&mut terminal, &app);
        assert!(closed.contains("Thread fixture"));
        assert!(!closed.contains("secret thread body"));
        let row = *app
            .markdown_details_popup_rows
            .borrow()
            .keys()
            .min()
            .unwrap();
        app.comment_list.pane_focus = DiscussionPaneFocus::Detail;
        app.comment_list.scroll = row;
        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.handle_comment_list_key(key);
        assert!(render(&mut terminal, &app).contains("secret thread body"));
        assert!(app.comment_list.open);
        app.handle_comment_list_key(key);
        assert!(!render(&mut terminal, &app).contains("secret thread body"));
    }

    #[test]
    fn comment_list_pr_comment_details_render_and_toggle_in_detail_pane() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_pr_for_test(PullRequest::for_test("owner", "repo", 1));
        app.pr_comments = std::sync::Arc::new(vec![crate::types::PrComment {
            is_minimized: false,
            id: Some(1),
            node_id: String::new(),
            html_url: String::new(),
            author: "alice".into(),
            body: "<details><summary>Popup fixture</summary>\n\nsecret popup body\n\n</details>"
                .into(),
            created_at: String::new(),
            updated_at: String::new(),
            comment_type: crate::types::PrCommentType::IssueComment,
            review_id: None,
            commit_id: None,
            reactions: Default::default(),
        }]);
        app.comment_list.open = true;
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let render = |terminal: &mut Terminal<TestBackend>, app: &App| {
            terminal
                .draw(|frame| crate::ui::review_view::draw(frame, app))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        let closed = render(&mut terminal, &app);
        assert!(closed.contains("Popup fixture"));
        assert!(!closed.contains("secret popup body"));
        let row = *app
            .markdown_details_popup_rows
            .borrow()
            .keys()
            .min()
            .unwrap();
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        app.comment_list.scroll = row;
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(render(&mut terminal, &app).contains("secret popup body"));
        app.handle_comment_list_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!render(&mut terminal, &app).contains("secret popup body"));
    }

    #[test]
    fn markdown_details_enter_toggles_rendered_summary_and_rebuilds_preview() {
        use ratatui::{Terminal, backend::TestBackend};
        let text = "<details><summary>Toggle fixture</summary>\n\n**secret body**\n\n</details>";
        for preview in [false, true] {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".into(),
                repo: "repo".into(),
            });
            let mut pr = PullRequest::for_test("owner", "repo", 1);
            pr.body = text.into();
            app.set_review_pr_for_test(pr);
            app.diff_focus = DiffFocus::DiffContent;
            app.diff_files = vec![DiffFile::from_patch(
                "README.md",
                "@@ -0,0 +1 @@\n+fixture",
                "added",
            )];
            app.markdown_preview_path = "README.md".into();
            if preview {
                app.markdown_preview_open = true;
                app.markdown_preview_content = text.into();
                app.pr_panel_view = PrPanelView::None;
            }
            let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
            let render = |terminal: &mut Terminal<TestBackend>, app: &App| {
                terminal
                    .draw(|frame| crate::ui::review_view::draw(frame, app))
                    .unwrap();
                terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>()
            };
            let closed = render(&mut terminal, &app);
            assert!(closed.contains("Toggle fixture"), "{closed}");
            assert!(!closed.contains("secret body"));
            let row = *app.markdown_details_rows.borrow().keys().min().unwrap();
            app.diff_cursor = row;
            app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            let opened = render(&mut terminal, &app);
            assert!(opened.contains("secret body"), "{opened}");
            assert_eq!(app.diff_cursor, row);
            assert!(app.markdown_details_rows.borrow().contains_key(&row));
            render(&mut terminal, &app);
            app.handle_key_review(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(!render(&mut terminal, &app).contains("secret body"));
        }
    }

    #[test]
    fn markdown_details_summary_keeps_blank_lines_around_it() {
        use ratatui::{Terminal, backend::TestBackend};
        let text = "Before paragraph\n\n<details><summary>Toggle fixture</summary>\n\nhidden\n\n</details>\n\n## After heading\n\nafter body";
        for preview in [false, true] {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: std::path::PathBuf::from("/tmp/repo"),
                owner: "owner".into(),
                repo: "repo".into(),
            });
            let mut pr = PullRequest::for_test("owner", "repo", 1);
            pr.body = text.into();
            app.set_review_pr_for_test(pr);
            app.diff_files = vec![DiffFile::from_patch(
                "README.md",
                "@@ -0,0 +1 @@\n+fixture",
                "added",
            )];
            app.markdown_preview_path = "README.md".into();
            if preview {
                app.diff_focus = DiffFocus::DiffContent;
                app.markdown_preview_open = true;
                app.markdown_preview_content = text.into();
                app.pr_panel_view = PrPanelView::None;
            }
            let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
            terminal
                .draw(|frame| crate::ui::review_view::draw(frame, &app))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let rows: Vec<String> = (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect();
            let row_of = |needle: &str| {
                rows.iter()
                    .position(|row| row.contains(needle))
                    .unwrap_or_else(|| panic!("{needle} missing: {rows:#?}"))
            };
            let before = row_of("Before paragraph");
            let summary = row_of("Toggle fixture");
            let after = row_of("After heading");
            assert_eq!(summary, before + 2, "preview={preview}: {rows:#?}");
            assert_eq!(after, summary + 2, "preview={preview}: {rows:#?}");
        }
    }

    #[test]
    fn vm_toggles_description_source_without_opening_the_selected_file() {
        use ratatui::{Terminal, backend::TestBackend};

        let body = "# Heading\n\n**bold** [link](https://example.com)\n\n<details><summary>Hidden</summary>\n\nsecret body\n\n</details>\n\n```rust\n    let value = 1;\n```\n\n<!-- comment -->";
        for with_file in [false, true] {
            let mut app = App::new_test(crate::local::LocalRepo {
                root: "/tmp/repo".into(),
                owner: "owner".into(),
                repo: "repo".into(),
            });
            let mut pr = PullRequest::for_test("owner", "repo", 1);
            pr.body = body.into();
            app.set_review_pr_for_test(pr);
            if with_file {
                app.diff_files = vec![DiffFile::from_patch(
                    "README.md",
                    "@@ -0,0 +1 @@\n+# File content",
                    "added",
                )];
            }
            let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
            let render = |terminal: &mut Terminal<TestBackend>, app: &App| {
                terminal
                    .draw(|frame| crate::ui::review_view::draw(frame, app))
                    .unwrap();
                terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>()
            };
            let rendered = render(&mut terminal, &app);
            assert!(!rendered.contains("# Heading"));
            assert!(!rendered.contains("secret body"));
            assert!(!app.markdown_details_rows.borrow().is_empty());

            app.diff_cursor = 8;
            app.diff_scroll = 4;
            for expected_source in [true, false] {
                for key in ['v', 'm'] {
                    app.handle_key_review(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
                }
                let displayed = render(&mut terminal, &app);
                for marker in [
                    "# Heading",
                    "**bold**",
                    "[link](https://example.com)",
                    "<details>",
                    "secret body",
                    "```rust",
                    "<!-- comment -->",
                ] {
                    assert_eq!(
                        displayed.contains(marker),
                        expected_source,
                        "{marker}: {displayed}"
                    );
                }
                assert_eq!(app.pr_panel_view, PrPanelView::Conversation);
                assert!(!app.markdown_preview_open());
                assert_eq!(app.diff_focus, DiffFocus::DiffContent);
                assert_eq!((app.diff_cursor, app.diff_scroll), (0, 0));
                assert_eq!(
                    app.markdown_details_rows.borrow().is_empty(),
                    expected_source
                );
                assert_eq!(app.pull_requests[0].body, body);
            }
        }
    }

    #[test]
    fn is_markdown_path_accepts_md_extensions() {
        assert!(is_markdown_path("docs/guide.md"));
        assert!(is_markdown_path("README.markdown"));
        assert!(is_markdown_path("docs/guide.md?plain=1"));
        assert!(!is_markdown_path("src/main.rs"));
    }

    #[test]
    fn resolve_prefers_local_file_over_diff() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("README.md"), "# From disk\n").unwrap();
        let file = DiffFile::from_patch(
            "README.md",
            "@@ -1,1 +1,1 @@\n-# From diff\n+# From diff",
            "modified",
        );

        let (content, source) = resolve_markdown_preview_content(
            "README.md",
            Some(dir.path()),
            dir.path(),
            None,
            &file,
        )
        .unwrap();

        assert_eq!(content, "# From disk\n");
        assert_eq!(source, MarkdownPreviewSource::File);
    }

    #[test]
    fn resolve_falls_back_to_diff_hunks() {
        let file = DiffFile::from_patch("NOTES.md", "@@ -0,0 +1,2 @@\n+# Hello\n+world", "added");

        let (content, source) =
            resolve_markdown_preview_content("NOTES.md", None, Path::new("/tmp"), None, &file)
                .unwrap();

        assert_eq!(content, "# Hello\nworld");
        assert_eq!(source, MarkdownPreviewSource::Diff);
    }

    #[test]
    fn toggle_opens_and_closes_inline_preview() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_files = vec![DiffFile::from_patch(
            "README.md",
            "@@ -0,0 +1,2 @@\n+# Hello\n+world",
            "added",
        )];
        app.diff_file_index = 0;

        app.toggle_markdown_preview();
        assert!(app.markdown_preview_open());
        assert_eq!(app.markdown_preview_content(), "# Hello\nworld");
        assert_eq!(app.diff_focus, DiffFocus::DiffContent);

        app.toggle_markdown_preview();
        assert!(!app.markdown_preview_open());
    }

    #[test]
    fn sync_closes_preview_when_file_changes() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.diff_files = vec![
            DiffFile::from_patch("README.md", "@@ -0,0 +1,1 @@\n+# A", "added"),
            DiffFile::from_patch("src/main.rs", "@@ -1,1 +1,1 @@\n-a\n+b", "modified"),
        ];
        app.diff_file_index = 0;
        app.toggle_markdown_preview();
        assert!(app.markdown_preview_open());

        app.diff_file_index = 1;
        app.sync_markdown_preview_with_current_file();
        assert!(!app.markdown_preview_open());
    }

    #[test]
    fn vm_toggles_markdown_preview_via_view_prefix_and_gm_does_not() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.screen = Screen::Review(0);
        app.diff_files = vec![DiffFile::from_patch(
            "README.md",
            "@@ -0,0 +1,1 @@\n+# Hi",
            "added",
        )];
        app.diff_file_index = 0;

        app.pending_prefix = Some(PendingPrefix::Jump);
        assert!(
            !app.handle_review_pending_g_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE))
        );
        assert!(!app.markdown_preview_open());

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE))
        );
        assert!(app.markdown_preview_open());

        app.pending_prefix = Some(PendingPrefix::View);
        assert!(
            app.handle_review_pending_v_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE))
        );
        assert!(!app.markdown_preview_open());
    }

    #[test]
    fn markdown_preview_lines_rebuild_only_when_width_or_content_changes() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp"),
            owner: "o".into(),
            repo: "r".into(),
        });
        app.diff_files = vec![DiffFile::from_patch(
            "README.md",
            "@@ -0,0 +1,1 @@\n+# Hello world from markdown preview",
            "added",
        )];
        app.diff_file_index = 0;
        app.toggle_markdown_preview();

        let _ = app
            .ensure_markdown_preview_lines(20, 1, |content| vec![Line::from(content.to_string())]);
        let _ = app.ensure_markdown_preview_lines(20, 1, |_| panic!("same key must reuse cache"));
        assert_eq!(app.markdown_preview_lines_rebuilds(), 1);

        let _ = app.ensure_markdown_preview_lines(12, 1, |content| {
            vec![Line::from(content.to_string()), Line::from("wrap")]
        });
        assert_eq!(app.markdown_preview_lines_rebuilds(), 2);
        assert_eq!(
            app.ensure_markdown_preview_lines(12, 1, |_| panic!("cached"))
                .len(),
            2
        );
        let _ = app.ensure_markdown_preview_lines(12, 2, |_| vec![Line::from("restyled")]);
        assert_eq!(app.markdown_preview_lines_rebuilds(), 3);
    }
}
