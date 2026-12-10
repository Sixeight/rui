use std::collections::{HashMap, HashSet};

use super::run_tasks::BgTasks;
use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone)]
pub(crate) struct LabelEditorPopup {
    pub(crate) key: (String, String, u64),
    pub(crate) pr_title: String,
    pub(crate) candidates: Vec<crate::types::PrLabel>,
    pub(crate) initial_selected: HashSet<String>,
    pub(crate) selected: HashSet<String>,
    pub(crate) index: usize,
    pub(crate) search: String,
    pub(crate) searching: bool,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
}

impl LabelEditorPopup {
    pub(crate) fn visible_indices(&self) -> Vec<usize> {
        let query = self.search.to_lowercase();
        self.candidates
            .iter()
            .enumerate()
            .filter(|(_, label)| label.name.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    pub(crate) fn has_changes(&self) -> bool {
        self.selected != self.initial_selected
    }

    pub(crate) fn change_counts(&self) -> (usize, usize) {
        let added = self
            .selected
            .iter()
            .filter(|name| !self.initial_selected.contains(*name))
            .count();
        let removed = self
            .initial_selected
            .iter()
            .filter(|name| !self.selected.contains(*name))
            .count();
        (added, removed)
    }

    fn selected_label_name(&self) -> Option<String> {
        let visible = self.visible_indices();
        let candidate_index = *visible.get(self.index)?;
        self.candidates
            .get(candidate_index)
            .map(|label| label.name.clone())
    }

    fn restore_selection(&mut self, previous_name: Option<&str>) {
        let visible = self.visible_indices();
        if visible.is_empty() {
            self.index = 0;
            return;
        }
        if let Some(name) = previous_name
            && let Some(pos) = visible
                .iter()
                .position(|&candidate_index| self.candidates[candidate_index].name == name)
        {
            self.index = pos;
            return;
        }
        self.index = self.index.min(visible.len() - 1);
    }

    fn ordered_selected_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.selected.iter().cloned().collect();
        names.sort_by(|left, right| {
            left.to_lowercase()
                .cmp(&right.to_lowercase())
                .then_with(|| left.cmp(right))
        });
        names
    }
}

fn merge_label_candidates(
    repo_labels: &[crate::types::PrLabel],
    pr_labels: &[crate::types::PrLabel],
    initial_selected: &HashSet<String>,
) -> Vec<crate::types::PrLabel> {
    let mut by_name: HashMap<String, crate::types::PrLabel> = HashMap::new();
    for label in pr_labels {
        by_name
            .entry(label.name.clone())
            .or_insert_with(|| label.clone());
    }
    for label in repo_labels {
        by_name
            .entry(label.name.clone())
            .and_modify(|existing| {
                if label.color.is_some() {
                    existing.color = label.color;
                }
            })
            .or_insert_with(|| label.clone());
    }
    let mut merged: Vec<crate::types::PrLabel> = by_name.into_values().collect();
    merged.sort_by(|left, right| {
        (!initial_selected.contains(&left.name))
            .cmp(&!initial_selected.contains(&right.name))
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    merged
}

impl App {
    pub(crate) fn label_editor(&self) -> Option<&LabelEditorPopup> {
        self.label_editor.as_ref()
    }

    pub(super) fn open_label_editor_for_current_pr(&mut self) {
        if self.local_mode {
            return;
        }
        let target_index = match self.screen {
            Screen::Review(index) => Some(index),
            Screen::List => {
                if self.focused_pr_group.is_some() {
                    None
                } else {
                    Some(self.selected_index)
                }
            }
        };
        let Some(pr) = target_index.and_then(|index| self.pull_requests.get(index)) else {
            return;
        };

        let repo_key = (pr.owner.clone(), pr.repo.clone());
        let initial_selected: HashSet<String> =
            pr.labels.iter().map(|label| label.name.clone()).collect();
        let cached = self.repo_labels_cache.get(&repo_key);
        let candidates = merge_label_candidates(
            cached.map(Vec::as_slice).unwrap_or(&[]),
            &pr.labels,
            &initial_selected,
        );
        self.set_popup_list_scroll(0);
        self.label_editor = Some(LabelEditorPopup {
            key: (pr.owner.clone(), pr.repo.clone(), pr.number),
            pr_title: pr.title.clone(),
            candidates,
            selected: initial_selected.clone(),
            initial_selected,
            index: 0,
            search: String::new(),
            searching: false,
            loading: cached.is_none(),
            error: None,
        });
        self.pending_repo_labels_fetch = Some(repo_key);
    }

    pub(super) fn schedule_repo_labels_fetch(&mut self, bg_tasks: &mut BgTasks) {
        if self.local_mode {
            self.pending_repo_labels_fetch = None;
            return;
        }
        let Some(repo_key) = self.pending_repo_labels_fetch.take() else {
            return;
        };
        if let Some((_, active_key)) = &bg_tasks.repo_labels
            && *active_key == repo_key
        {
            return;
        }
        let (owner, repo) = repo_key.clone();
        bg_tasks.repo_labels = Some((
            crate::telemetry::spawn_blocking_result("fetch_repo_labels", move || {
                github::client::fetch_repo_labels(&owner, &repo)
            }),
            repo_key,
        ));
    }

    pub(super) fn apply_repo_labels_result(
        &mut self,
        repo_key: (String, String),
        result: Result<Vec<crate::types::PrLabel>>,
    ) -> bool {
        match result {
            Ok(labels) => {
                self.repo_labels_cache
                    .insert(repo_key.clone(), labels.clone());
                if let Some(editor) = self.label_editor.as_mut()
                    && editor.key.0 == repo_key.0
                    && editor.key.1 == repo_key.1
                {
                    let previous_name = editor.selected_label_name();
                    let pr_fallback: Vec<crate::types::PrLabel> = editor
                        .candidates
                        .iter()
                        .filter(|label| {
                            editor.initial_selected.contains(&label.name)
                                || editor.selected.contains(&label.name)
                        })
                        .cloned()
                        .collect();
                    editor.candidates =
                        merge_label_candidates(&labels, &pr_fallback, &editor.initial_selected);
                    editor.loading = false;
                    editor.error = None;
                    editor.restore_selection(previous_name.as_deref());
                    return true;
                }
                false
            }
            Err(error) => {
                if let Some(editor) = self.label_editor.as_mut()
                    && editor.key.0 == repo_key.0
                    && editor.key.1 == repo_key.1
                {
                    editor.loading = false;
                    editor.error = Some(format!("Failed to load labels: {error:#}"));
                    return true;
                }
                false
            }
        }
    }

    pub(super) fn handle_label_editor_key(&mut self, key: KeyEvent) {
        let Some(searching) = self.label_editor.as_ref().map(|editor| editor.searching) else {
            return;
        };

        if searching {
            let visible_len = self
                .label_editor
                .as_ref()
                .map_or(0, |editor| editor.visible_indices().len());
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                if let Some(editor) = self.label_editor.as_mut() {
                    match key.code {
                        KeyCode::Char('n') if visible_len > 0 => {
                            editor.index = (editor.index + 1).min(visible_len - 1);
                        }
                        KeyCode::Char('p') => {
                            editor.index = editor.index.saturating_sub(1);
                        }
                        KeyCode::Char('w') => {
                            let trimmed = editor.search.trim_end();
                            let cut = trimmed
                                .rfind(char::is_whitespace)
                                .map(|idx| idx + 1)
                                .unwrap_or(0);
                            editor.search.truncate(cut);
                            editor.index = 0;
                            self.set_popup_list_scroll(0);
                        }
                        _ => {}
                    }
                }
                return;
            }
            match key.code {
                KeyCode::Esc => {
                    if let Some(editor) = self.label_editor.as_mut() {
                        editor.search.clear();
                        editor.searching = false;
                        editor.index = 0;
                    }
                    self.set_popup_list_scroll(0);
                }
                KeyCode::Enter | KeyCode::Tab => {
                    if let Some(editor) = self.label_editor.as_mut() {
                        editor.searching = false;
                    }
                }
                KeyCode::Down if visible_len > 0 => {
                    if let Some(editor) = self.label_editor.as_mut() {
                        editor.index = (editor.index + 1).min(visible_len - 1);
                    }
                }
                KeyCode::Up => {
                    if let Some(editor) = self.label_editor.as_mut() {
                        editor.index = editor.index.saturating_sub(1);
                    }
                }
                KeyCode::Backspace => {
                    if let Some(editor) = self.label_editor.as_mut() {
                        editor.search.pop();
                        editor.index = 0;
                    }
                    self.set_popup_list_scroll(0);
                }
                KeyCode::Char(character)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    if let Some(editor) = self.label_editor.as_mut() {
                        editor.search.push(character);
                        editor.index = 0;
                    }
                    self.set_popup_list_scroll(0);
                }
                _ => {}
            }
            return;
        }

        let (current_index, visible_indices) = match self.label_editor.as_ref() {
            Some(editor) => (editor.index, editor.visible_indices()),
            None => return,
        };
        if let Some(next_index) = self.popup_list_target(key, current_index, visible_indices.len())
        {
            if let Some(editor) = self.label_editor.as_mut() {
                editor.index = next_index;
            }
            return;
        }

        match key.code {
            KeyCode::Char(' ') => {
                if let Some(editor) = self.label_editor.as_mut()
                    && let Some(&candidate_index) = visible_indices.get(editor.index)
                    && let Some(label) = editor.candidates.get(candidate_index)
                {
                    let name = label.name.clone();
                    if !editor.selected.remove(&name) {
                        editor.selected.insert(name);
                    }
                }
            }
            KeyCode::Char('/') => {
                if let Some(editor) = self.label_editor.as_mut() {
                    editor.searching = true;
                }
            }
            KeyCode::Enter => {
                if let Some(editor) = self.label_editor.take()
                    && editor.has_changes()
                {
                    self.pending_action = Some(PendingAction::SetPrLabels {
                        key: editor.key.clone(),
                        labels: editor.ordered_selected_names(),
                    });
                }
            }
            KeyCode::Esc => {
                let has_query = self
                    .label_editor
                    .as_ref()
                    .is_some_and(|editor| !editor.search.is_empty());
                if has_query {
                    if let Some(editor) = self.label_editor.as_mut() {
                        editor.search.clear();
                        editor.index = 0;
                    }
                    self.set_popup_list_scroll(0);
                } else {
                    self.label_editor = None;
                }
            }
            KeyCode::Char('q') => {
                self.label_editor = None;
            }
            _ => {}
        }
    }

    pub(super) fn paste_label_editor_search(&mut self, text: &str) {
        if let Some(editor) = self.label_editor.as_mut()
            && editor.searching
        {
            editor.search.push_str(text);
            editor.index = 0;
            self.set_popup_list_scroll(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PrLabel;

    fn label(name: &str, color: Option<(u8, u8, u8)>) -> PrLabel {
        PrLabel {
            name: name.into(),
            color,
        }
    }

    fn app_with_pr() -> App {
        let mut app = App::new_test(LocalRepo {
            root: PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 7);
        pr.title = "Improve diff view".into();
        pr.labels = vec![label("bug", Some((215, 58, 74)))];
        app.pull_requests = vec![pr];
        app.repo_labels_cache.insert(
            ("owner".into(), "repo".into()),
            vec![
                label("enhancement", Some((162, 238, 239))),
                label("bug", Some((215, 58, 74))),
                label("good first issue", Some((112, 87, 255))),
            ],
        );
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn label_editor_opens_from_list_and_review_with_attached_labels_first() {
        for screen in [Screen::List, Screen::Review(0)] {
            let mut app = app_with_pr();
            app.screen = screen;

            press(&mut app, KeyCode::Char('#'));

            let editor = app.label_editor().expect("label editor should open");
            assert_eq!(editor.key, ("owner".into(), "repo".into(), 7));
            assert!(!editor.loading);
            let names: Vec<&str> = editor
                .candidates
                .iter()
                .map(|label| label.name.as_str())
                .collect();
            assert_eq!(names, vec!["bug", "enhancement", "good first issue"]);
            assert!(editor.selected.contains("bug"));
            assert!(!editor.selected.contains("enhancement"));
            assert_eq!(
                app.pending_repo_labels_fetch,
                Some(("owner".into(), "repo".into()))
            );
        }
    }

    #[test]
    fn label_editor_is_disabled_in_local_mode() {
        for screen in [Screen::List, Screen::Review(0)] {
            let mut app = app_with_pr();
            app.local_mode = true;
            app.screen = screen;

            press(&mut app, KeyCode::Char('#'));

            assert!(app.label_editor().is_none());
        }
    }

    #[test]
    fn toggle_and_apply_queues_set_pr_labels_action() {
        let mut app = app_with_pr();
        press(&mut app, KeyCode::Char('#'));

        // Uncheck "bug", move to "enhancement", check it, then apply.
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Enter);

        assert!(app.label_editor().is_none());
        match app.pending_action {
            Some(PendingAction::SetPrLabels {
                ref key,
                ref labels,
            }) => {
                assert_eq!(key, &("owner".into(), "repo".into(), 7));
                assert_eq!(labels, &["enhancement".to_string()]);
            }
            _ => panic!("expected SetPrLabels pending action"),
        }
    }

    #[test]
    fn enter_without_changes_closes_without_starting_a_mutation() {
        let mut app = app_with_pr();
        press(&mut app, KeyCode::Char('#'));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Enter);

        assert!(app.label_editor().is_none());
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn search_allows_spaces_and_esc_clears_query_before_closing() {
        let mut app = app_with_pr();
        press(&mut app, KeyCode::Char('#'));

        press(&mut app, KeyCode::Char('/'));
        for ch in "good first".chars() {
            press(&mut app, KeyCode::Char(ch));
        }
        assert!(app.is_text_input_active());
        // Enter exits search mode so Space can toggle the filtered label.
        press(&mut app, KeyCode::Enter);
        assert!(!app.label_editor().unwrap().searching);
        assert_eq!(app.label_editor().unwrap().visible_indices().len(), 1);

        press(&mut app, KeyCode::Char(' '));
        assert!(
            app.label_editor()
                .unwrap()
                .selected
                .contains("good first issue")
        );

        // First Esc clears the filter query without closing the popup.
        press(&mut app, KeyCode::Esc);
        assert!(app.label_editor().is_some());
        assert!(app.label_editor().unwrap().search.is_empty());

        // Second Esc closes and discards edits.
        press(&mut app, KeyCode::Esc);
        assert!(app.label_editor().is_none());
        assert!(app.pending_action.is_none());
    }

    #[test]
    fn repo_labels_result_merges_candidates_without_dropping_in_progress_selection() {
        let mut app = app_with_pr();
        app.repo_labels_cache.clear();
        press(&mut app, KeyCode::Char('#'));
        assert!(app.label_editor().unwrap().loading);

        // User toggles "bug" off before the fetch finishes.
        press(&mut app, KeyCode::Char(' '));
        assert!(!app.label_editor().unwrap().selected.contains("bug"));

        let changed = app.apply_repo_labels_result(
            ("owner".into(), "repo".into()),
            Ok(vec![
                label("docs", Some((0, 117, 202))),
                label("bug", Some((215, 58, 74))),
            ]),
        );

        assert!(changed);
        let editor = app.label_editor().unwrap();
        assert!(!editor.loading);
        assert!(!editor.selected.contains("bug"));
        assert_eq!(editor.candidates.len(), 2);
        assert_eq!(editor.candidates[0].name, "bug");
        assert_eq!(editor.candidates[1].name, "docs");
    }

    #[test]
    fn search_owns_global_shortcut_characters() {
        let mut app = app_with_pr();
        press(&mut app, KeyCode::Char('#'));
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Char('Q'));
        press(&mut app, KeyCode::Char('?'));

        assert!(app.running);
        assert!(!app.help_open);
        assert_eq!(app.label_editor().unwrap().search, "Q?");
    }
}
