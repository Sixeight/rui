use super::run_tasks::BgTasks;
use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PrListRow {
    Pr(usize),
    Group {
        name: String,
        count: usize,
        collapsed: bool,
    },
}

impl App {
    pub(super) fn build_pr_list_rows(
        &self,
        visible: &[usize],
        collapsed: &[CollapsedPrGroup],
    ) -> Vec<PrListRow> {
        let mut folded = collapsed.iter().peekable();
        let mut rows = Vec::with_capacity(visible.len() + collapsed.len());
        let mut previous = None;
        for position in 0..=visible.len() {
            while let Some(group) = folded.peek().filter(|group| group.before == position) {
                rows.push(PrListRow::Group {
                    name: group.name.clone(),
                    count: group.count,
                    collapsed: true,
                });
                folded.next();
            }
            let Some(&index) = visible.get(position) else {
                break;
            };
            let group = self.display_group_of(&self.pull_requests[index]);
            if group != previous
                && let Some(name) = group
            {
                let count = visible[position..]
                    .iter()
                    .take_while(|&&index| {
                        self.display_group_of(&self.pull_requests[index]) == Some(name)
                    })
                    .count();
                rows.push(PrListRow::Group {
                    name: name.to_string(),
                    count,
                    collapsed: false,
                });
            }
            previous = group;
            rows.push(PrListRow::Pr(index));
        }
        rows
    }

    pub(crate) fn pr_list_rows(&self) -> Rc<Vec<PrListRow>> {
        self.visible_prs();
        self.cached_visible_prs
            .borrow()
            .as_ref()
            .map_or_else(Default::default, |cache| Rc::clone(&cache.list_rows))
    }

    pub(crate) fn pr_list_row_selected(&self, row: &PrListRow) -> bool {
        match row {
            PrListRow::Pr(index) => {
                self.focused_pr_group.is_none() && self.selected_index == *index
            }
            PrListRow::Group { name, .. } => self.focused_pr_group.as_ref() == Some(name),
        }
    }

    pub(crate) fn focused_pr_group(&self) -> Option<&str> {
        self.focused_pr_group.as_deref()
    }

    pub(super) fn select_pr_list_row(&mut self, row: &PrListRow) {
        match row {
            PrListRow::Pr(index) => {
                self.focused_pr_group = None;
                self.selected_index = *index;
            }
            PrListRow::Group { name, .. } => self.focused_pr_group = Some(name.clone()),
        }
    }

    pub(super) fn save_sections(&mut self) {
        github::client::save_pr_groups(
            &self.local_repo.owner,
            &self.local_repo.repo,
            &self.pr_groups,
        );
        self.pr_version = self.pr_version.wrapping_add(1);
        if matches!(self.screen, Screen::List) {
            self.clamp_selection();
        }
    }

    pub(super) fn sectioned_prs_not_open(&self) -> Vec<u64> {
        self.pr_groups
            .assigned_numbers()
            .filter(|&number| {
                !self.pull_requests.iter().any(|pr| {
                    self.pr_store_key(pr) == number
                        && self.repo_in_scope(&pr.owner, &pr.repo)
                        && pr.state == crate::types::PrState::Open
                })
            })
            .collect()
    }

    pub(super) fn start_closed_section_pr_lookup(&self, bg_tasks: &mut BgTasks) {
        if self.local_mode || self.org_wide() || bg_tasks.closed_section_prs.is_some() {
            return;
        }
        let numbers = self.sectioned_prs_not_open();
        if numbers.is_empty() {
            return;
        }
        let owner = self.local_repo.owner.clone();
        let repo = self.local_repo.repo.clone();
        bg_tasks.closed_section_prs = Some(crate::telemetry::spawn_blocking_result(
            "fetch_closed_section_prs",
            move || github::client::fetch_closed_pr_numbers(&owner, &repo, &numbers),
        ));
    }

    pub(super) fn remove_closed_prs_from_sections(&mut self, closed: &[u64]) -> bool {
        let changed = self
            .pr_groups
            .unassign_closed(&closed.iter().copied().collect());
        if changed {
            self.save_sections();
        }
        changed
    }

    pub(super) fn toggle_section_fold_at_cursor(&mut self) {
        if !self.search.query().is_empty() {
            self.set_flash_message("Clear search to fold sections".into());
            return;
        }
        let section = self.focused_pr_group.clone().or_else(|| {
            let pr = self.pull_requests.get(self.selected_index)?;
            self.display_group_of(pr).map(str::to_string)
        });
        let Some(name) = section else {
            let names = self.pr_groups.names().to_vec();
            if names.is_empty() {
                self.set_flash_message("No sections to fold".into());
                return;
            }
            for name in names {
                if !self.pr_groups.is_collapsed(&name) {
                    self.pr_groups.toggle_collapsed(&name);
                }
            }
            self.set_flash_message("Folded all sections".into());
            self.save_sections();
            return;
        };
        let collapsed = self.pr_groups.toggle_collapsed(&name);
        let message = if collapsed { "Folded" } else { "Unfolded" };
        self.set_flash_message(format!("{message} {name}"));
        if collapsed {
            self.focused_pr_group = Some(name);
        }
        self.save_sections();
    }

    pub(super) fn fold_all_sections(&mut self, collapse: bool) {
        if !self.search.query().is_empty() {
            self.set_flash_message("Clear search to fold sections".into());
            return;
        }
        let names = self.pr_groups.names().to_vec();
        if names.is_empty() {
            self.set_flash_message("No sections to fold".into());
            return;
        }
        for name in &names {
            if self.pr_groups.is_collapsed(name) != collapse {
                self.pr_groups.toggle_collapsed(name);
            }
        }
        if collapse {
            let current_section = self.focused_pr_group.clone().or_else(|| {
                let pr = self.pull_requests.get(self.selected_index)?;
                self.display_group_of(pr).map(str::to_string)
            });
            if let Some(name) = current_section {
                self.focused_pr_group = Some(name);
            }
            self.set_flash_message("Folded all sections".into());
        } else {
            self.focused_pr_group = None;
            self.set_flash_message("Unfolded all sections".into());
        }
        self.save_sections();
    }

    pub(super) fn select_list_position(&mut self, position: usize) {
        let visible = self.visible_prs();
        if let Some(&index) = visible.get(position).or_else(|| visible.last()) {
            self.selected_index = index;
        }
        self.clamp_selection();
    }

    fn section_count(&self) -> usize {
        let names = self.pr_groups.names();
        names.len() + usize::from(!names.iter().any(|name| name == crate::types::LATER_GROUP))
    }

    pub(super) fn toggle_section_of_selected_prs(&mut self) {
        let visible = self.visible_prs();
        let Some(position) = visible.iter().position(|&i| i == self.selected_index) else {
            return;
        };
        let numbers: Vec<u64> = if self.marked_prs.is_empty() {
            vec![self.pr_store_key(&self.pull_requests[self.selected_index])]
        } else {
            self.marked_prs
                .iter()
                .map(|&i| self.pr_store_key(&self.pull_requests[i]))
                .collect()
        };
        let in_section = numbers
            .iter()
            .any(|&number| self.pr_groups.group_of(number).is_some());
        let message = if in_section {
            for &number in &numbers {
                let _ = self.pr_groups.assign(number, None);
            }
            "Moved to Ungrouped".to_string()
        } else if self.section_count() > 1 && !self.show_pr_history {
            self.open_section_move(numbers, Some(position));
            return;
        } else {
            let later = crate::types::LATER_GROUP;
            for &number in &numbers {
                let _ = self.pr_groups.assign(number, Some(later));
            }
            format!("Moved to {later}")
        };
        self.marked_prs.clear();
        self.set_flash_message(message);
        self.save_sections();
        self.select_list_position(position);
    }

    fn shown_section_names(&self) -> Vec<String> {
        self.pr_list_rows()
            .iter()
            .filter_map(|row| match row {
                PrListRow::Group { name, .. } => Some(name.clone()),
                PrListRow::Pr(_) => None,
            })
            .collect()
    }

    pub(super) fn jump_to_section_header(&mut self, forward: bool) {
        let rows = self.pr_list_rows();
        let current = rows.iter().position(|row| self.pr_list_row_selected(row));
        let headers: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row, PrListRow::Group { .. }))
            .map(|(position, _)| position)
            .collect();
        let (Some(&first), Some(&last)) = (headers.first(), headers.last()) else {
            self.set_flash_message("No sections".into());
            return;
        };
        let target = match (current, forward) {
            (Some(current), true) => headers.iter().copied().find(|&p| p > current),
            (Some(current), false) => headers.iter().rev().copied().find(|&p| p < current),
            (None, _) => None,
        }
        .unwrap_or(if forward { first } else { last });
        self.select_pr_list_row(&rows[target]);
    }

    fn move_section_past_neighbor(&mut self, name: &str, down: bool) {
        if !self.search.query().is_empty() {
            self.set_flash_message("Clear search to move sections".into());
            return;
        }
        let headers = self.shown_section_names();
        let Some(shown) = headers.iter().position(|header| header == name) else {
            return;
        };
        let neighbor = if down {
            headers.get(shown + 1)
        } else {
            shown.checked_sub(1).and_then(|i| headers.get(i))
        };
        let names = self.pr_groups.names();
        let position = |target: &str| names.iter().position(|group| group == target);
        let (Some(neighbor), Some(from)) = (neighbor, position(name)) else {
            return;
        };
        let Some(to) = position(neighbor) else {
            return;
        };
        self.move_section_by(name, to as isize - from as isize);
    }

    pub(super) fn handle_pr_group_key(&mut self, key: KeyEvent) -> bool {
        let Some(name) = self.focused_pr_group.clone() else {
            return false;
        };
        if self.pending_prefix == Some(PendingPrefix::Filter) {
            return false;
        }
        if self.pending_prefix == Some(PendingPrefix::Fold) {
            if matches!(key.code, KeyCode::Char('f' | 'M' | 'R')) {
                return false;
            }
            self.clear_pending_prefix();
            return true;
        }
        if self.pending_prefix == Some(PendingPrefix::Jump) {
            if matches!(key.code, KeyCode::Char('g' | 'G')) {
                return false;
            }
            self.clear_pending_prefix();
            return true;
        }
        if self.pending_prefix == Some(PendingPrefix::Agent) {
            if matches!(key.code, KeyCode::Char('l' | 'r' | 'p' | 'h')) {
                return false;
            }
            self.clear_pending_prefix();
            return true;
        }
        if self.pending_prefix.is_some() {
            self.clear_pending_prefix();
            return true;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char('l' | 'h') => {
                if !self.search.query().is_empty() {
                    self.set_flash_message("Clear search to fold sections".into());
                } else {
                    self.pr_groups.toggle_collapsed(&name);
                    self.save_sections();
                }
            }
            KeyCode::Char('J' | 'K' | 'a') if name == super::requests::REQUESTS_GROUP => {
                self.set_flash_message(
                    "Requests come from agents; open a PR and press a to clear one".into(),
                );
            }
            KeyCode::Char('J') => self.move_section_past_neighbor(&name, true),
            KeyCode::Char('K') => self.move_section_past_neighbor(&name, false),
            KeyCode::Char('a') => self.open_section_actions(name),
            KeyCode::Char('o') => {
                if let Some(url) = self.pr_groups.issue_url(&name) {
                    open_in_browser(url);
                } else {
                    self.set_flash_message("No issue URL set for this section".into());
                }
            }
            KeyCode::Char('d' | 'u' | 'b' | 'r')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                return false;
            }
            KeyCode::Char(
                'j' | 'k' | 'g' | 'G' | 'b' | '{' | '}' | 'f' | '/' | 'z' | 'S' | 'Q',
            )
            | KeyCode::Esc
            | KeyCode::Tab
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right => return false,
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new_test(LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.pull_requests = (1..=3)
            .map(|number| {
                let mut pr = PullRequest::for_test("owner", "repo", number);
                pr.is_author = true;
                pr
            })
            .collect();
        app.loading = false;
        app
    }

    fn key(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn choose(app: &mut App, label: &str) {
        let index = app
            .section_popup_labels()
            .iter()
            .position(|item| item == label)
            .unwrap();
        app.section_popup.as_mut().unwrap().index = index;
        key(app, KeyCode::Enter);
    }

    fn move_action(app: &mut App) {
        key(app, KeyCode::Char('a'));
        app.list_action_popup_index = app
            .available_list_actions()
            .iter()
            .position(|label| *label == "Move to section")
            .unwrap();
        key(app, KeyCode::Enter);
    }

    #[test]
    fn section_create_moves_only_marked_prs_and_keeps_same_destination_assigned() {
        let mut app = app();
        app.marked_prs = [0, 2].into_iter().collect();
        app.selected_index = 1;
        move_action(&mut app);
        choose(&mut app, "+ Create section");
        app.handle_paste("PROJ-1234 Catalog");
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.pr_groups.group_of(1), Some("PROJ-1234 Catalog"));
        assert_eq!(app.pr_groups.group_of(2), None);
        assert_eq!(app.pr_groups.group_of(3), Some("PROJ-1234 Catalog"));
        assert!(app.marked_prs.is_empty());
        app.selected_index = 0;
        move_action(&mut app);
        choose(&mut app, "PROJ-1234 Catalog");
        assert_eq!(app.pr_groups.group_of(1), Some("PROJ-1234 Catalog"));
        move_action(&mut app);
        choose(&mut app, "Ungrouped");
        assert_eq!(app.pr_groups.group_of(1), None);
    }

    #[test]
    fn section_cancel_preserves_marks_and_assignments() {
        let mut app = app();
        app.marked_prs = [0, 1].into_iter().collect();
        let before = app.pr_groups.clone();
        move_action(&mut app);
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.marked_prs.len(), 2);
        assert_eq!(app.pr_groups, before);
    }

    #[test]
    fn section_input_owns_shortcut_characters_and_rejects_duplicate_name() {
        let mut app = app();
        app.pr_groups.create("Devices").unwrap();
        key(&mut app, KeyCode::Char('S'));
        choose(&mut app, "+ Create section");
        for character in "Q?".chars() {
            key(&mut app, KeyCode::Char(character));
        }
        assert!(app.running);
        assert!(!app.help_open);
        textarea_set(&mut app.section_popup.as_mut().unwrap().input, "Devices");
        key(&mut app, KeyCode::Enter);
        assert!(app.section_popup.as_ref().unwrap().error.is_some());
        assert_eq!(app.pr_groups.names(), &["Devices"]);
    }

    #[test]
    fn section_manager_can_rename_link_and_delete_empty_sections() {
        let mut app = app();
        app.pr_groups.create("Catalog").unwrap();
        key(&mut app, KeyCode::Char('S'));
        choose(&mut app, "Catalog");
        choose(&mut app, "Rename section");
        textarea_set(
            &mut app.section_popup.as_mut().unwrap().input,
            "Catalog API",
        );
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Char('S'));
        choose(&mut app, "Catalog API");
        choose(&mut app, "Edit issue URL");
        app.handle_paste("https://linear.app/team/issue/PROJ-1234");
        key(&mut app, KeyCode::Enter);
        assert_eq!(
            app.pr_groups.issue_url("Catalog API"),
            Some("https://linear.app/team/issue/PROJ-1234")
        );
        key(&mut app, KeyCode::Char('S'));
        choose(&mut app, "Catalog API");
        choose(&mut app, "Delete section (PRs return to Ungrouped)");
        assert!(app.pr_groups.names().contains(&"Catalog API".into()));
        key(&mut app, KeyCode::Enter);
        assert!(!app.pr_groups.names().contains(&"Catalog API".into()));
    }

    #[test]
    fn section_headers_participate_in_navigation_and_block_pr_actions() {
        let mut app = app();
        app.pr_groups.assign(3, Some("Devices")).unwrap();
        app.pr_groups.toggle_collapsed("Devices");
        key(&mut app, KeyCode::Char('G'));
        assert_eq!(app.focused_pr_group(), Some("Devices"));
        for code in ['x', '!', 'd', 'z', 'e', 'g', 'a'] {
            key(&mut app, KeyCode::Char(code));
        }
        assert!(!app.close_confirm);
        assert!(!app.merge_popup);
        assert!(!app.draft_confirm);
        assert!(app.pending_action.is_none());
        assert_eq!(app.pr_groups.group_of(3), Some("Devices"));
        key(&mut app, KeyCode::Enter);
        assert!(!app.pr_groups.is_collapsed("Devices"));
        key(&mut app, KeyCode::Char('j'));
        assert_eq!(app.focused_pr_group(), None);
        assert_eq!(app.pull_requests[app.selected_index].number, 3);
    }

    fn header_names(app: &App) -> Vec<String> {
        app.shown_section_names()
    }

    #[test]
    fn shift_j_and_k_on_a_header_swap_it_with_the_next_shown_section() {
        let mut app = app();
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.create("Empty").unwrap();
        app.pr_groups.assign(2, Some("Notifications")).unwrap();
        app.pr_groups.toggle_collapsed("Notifications");
        app.clamp_selection();
        key(&mut app, KeyCode::Char('G'));
        assert_eq!(app.focused_pr_group(), Some("Notifications"));

        key(&mut app, KeyCode::Char('K'));
        assert_eq!(header_names(&app), ["Notifications", "Devices"]);
        assert_eq!(app.pr_groups.names(), ["Notifications", "Devices", "Empty"]);
        assert_eq!(app.focused_pr_group(), Some("Notifications"));
        assert_eq!(app.flash_message(), Some("Moved section Notifications"));

        key(&mut app, KeyCode::Char('K'));
        assert_eq!(header_names(&app), ["Notifications", "Devices"]);

        key(&mut app, KeyCode::Char('J'));
        assert_eq!(header_names(&app), ["Devices", "Notifications"]);
        assert_eq!(app.pr_groups.names(), ["Devices", "Notifications", "Empty"]);
        assert_eq!(app.focused_pr_group(), Some("Notifications"));
    }

    #[test]
    fn braces_jump_between_section_headers_and_wrap() {
        let mut app = app();
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.assign(3, Some("Notifications")).unwrap();
        app.pr_groups.toggle_collapsed("Notifications");
        app.clamp_selection();
        key(&mut app, KeyCode::Char('g'));
        key(&mut app, KeyCode::Char('g'));
        assert!(matches!(app.pr_list_rows()[0], PrListRow::Pr(_)));
        assert_eq!(app.focused_pr_group(), None);

        let mut forward = Vec::new();
        for _ in 0..3 {
            key(&mut app, KeyCode::Char('}'));
            forward.push(app.focused_pr_group().unwrap().to_string());
        }
        assert_eq!(forward, ["Devices", "Notifications", "Devices"]);

        key(&mut app, KeyCode::Char('{'));
        assert_eq!(app.focused_pr_group(), Some("Notifications"));
        key(&mut app, KeyCode::Char('{'));
        assert_eq!(app.focused_pr_group(), Some("Devices"));
    }

    #[test]
    fn open_brace_on_a_pr_inside_a_section_jumps_to_its_header() {
        let mut app = app();
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.assign(2, Some("Devices")).unwrap();
        app.clamp_selection();
        app.selected_index = 1;

        key(&mut app, KeyCode::Char('{'));
        assert_eq!(app.focused_pr_group(), Some("Devices"));
    }

    #[test]
    fn braces_report_when_there_are_no_sections() {
        let mut app = app();
        app.clamp_selection();
        let before = app.selected_index;
        key(&mut app, KeyCode::Char('}'));
        assert_eq!(app.selected_index, before);
        assert_eq!(app.focused_pr_group(), None);
        assert_eq!(app.flash_message(), Some("No sections"));
    }

    #[test]
    fn shift_k_on_a_header_does_not_reorder_sections_while_searching() {
        let mut app = app();
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.assign(2, Some("Notifications")).unwrap();
        key(&mut app, KeyCode::Char('/'));
        app.handle_paste("#");
        key(&mut app, KeyCode::Enter);
        app.focused_pr_group = Some("Notifications".into());

        key(&mut app, KeyCode::Char('K'));
        assert_eq!(app.pr_groups.names(), ["Devices", "Notifications"]);
        assert_eq!(app.flash_message(), Some("Clear search to move sections"));
    }

    #[test]
    fn section_navigation_recovers_after_last_pr_moves_into_folded_later() {
        let mut app = app();
        app.pull_requests.truncate(1);
        app.pr_groups.toggle_collapsed(crate::types::LATER_GROUP);
        key(&mut app, KeyCode::Char('m'));
        key(&mut app, KeyCode::Enter);
        assert!(!app.pr_groups.is_collapsed(crate::types::LATER_GROUP));
    }

    #[test]
    fn section_move_targets_survive_pr_reordering_while_popup_is_open() {
        let mut app = app();
        app.pr_groups.create("Devices").unwrap();
        app.marked_prs = [0, 2].into_iter().collect();
        move_action(&mut app);
        app.pull_requests.swap(0, 1);
        choose(&mut app, "Devices");
        assert_eq!(app.pr_groups.group_of(1), Some("Devices"));
        assert_eq!(app.pr_groups.group_of(2), None);
        assert_eq!(app.pr_groups.group_of(3), Some("Devices"));
    }

    #[test]
    fn section_rendering_selects_the_header_and_fits_small_popups() {
        let mut app = app();
        app.pr_groups.assign(1, Some("PROJ-1234 Catalog")).unwrap();
        app.pr_groups.assign(2, Some("PROJ-1234 Catalog")).unwrap();
        app.pr_groups.assign(3, Some("Later")).unwrap();
        app.pr_groups.toggle_collapsed("Later");
        app.clamp_selection();
        key(&mut app, KeyCode::Char('G'));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 18)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, &app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let lines: Vec<String> = (0..18)
            .map(|y| {
                (0..110)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect()
            })
            .collect();
        let row = lines
            .iter()
            .position(|line| line.contains("▸ Later  1"))
            .unwrap();
        assert_eq!(
            buffer.cell((3, row as u16)).unwrap().bg,
            crate::ui::theme::selected_row_bg()
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("▾ PROJ-1234 Catalog  2"))
        );
        key(&mut app, KeyCode::Char('S'));
        for (width, height) in [(110, 18), (30, 8), (3, 2)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| crate::ui::list::draw(frame, &app))
                .unwrap();
        }
    }

    #[test]
    fn section_popup_yields_display_and_keyboard_to_help() {
        let mut app = app();
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Char('?'));
        assert_eq!(app.active_overlay(), Some(OverlayState::Help));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 24)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, &app))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(!text.contains(" Sections "));
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.active_overlay(), Some(OverlayState::Sections));
    }

    #[test]
    fn sections_whose_prs_all_closed_disappear_after_a_refresh() {
        let mut app = app();
        app.pr_groups.assign(1, Some("Active")).unwrap();
        app.pr_groups.assign(8, Some("Active")).unwrap();
        app.pr_groups.assign(9, Some("Done")).unwrap();
        app.pr_groups.assign(3, Some("Done")).unwrap();
        app.pr_groups.create("Planned").unwrap();
        let mut merged = PullRequest::for_test("owner", "repo", 3);
        merged.state = crate::types::PrState::Merged;
        let mut prs = app.pull_requests.clone();
        prs[2] = merged;
        app.handle_pr_list_refresh_result(prs);
        app.focused_pr_group = Some("Done".into());

        let mut lookup = app.sectioned_prs_not_open();
        lookup.sort_unstable();
        assert_eq!(lookup, [3, 8, 9]);

        app.remove_closed_prs_from_sections(&[3, 9]);

        assert_eq!(app.pr_groups.names(), ["Active", "Planned"]);
        assert_eq!(app.pr_groups.group_of(8), Some("Active"));
        assert_eq!(app.focused_pr_group(), None);
    }

    #[test]
    fn section_search_restart_moves_selection_out_of_folded_prs() {
        let mut app = app();
        app.pull_requests.truncate(1);
        app.pr_groups.assign(1, Some("Devices")).unwrap();
        app.pr_groups.toggle_collapsed("Devices");
        key(&mut app, KeyCode::Char('/'));
        app.handle_paste("Devices");
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Char('G'));
        assert_eq!(app.focused_pr_group(), None);
        assert_eq!(app.visible_prs().as_ref(), &[0]);
        key(&mut app, KeyCode::Char('/'));
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.focused_pr_group(), Some("Devices"));
        key(&mut app, KeyCode::Char('x'));
        assert!(!app.close_confirm);
    }

    #[test]
    fn pr_list_rows_reuses_cached_rows_across_selection_moves() {
        let mut app = app();
        app.pr_groups.assign(1, Some("Review")).unwrap();
        let initial = app.pr_list_rows();

        key(&mut app, KeyCode::Char('j'));
        let after_j = app.pr_list_rows();
        assert!(std::rc::Rc::ptr_eq(&initial, &after_j));

        key(&mut app, KeyCode::Char('k'));
        let after_k = app.pr_list_rows();
        assert!(std::rc::Rc::ptr_eq(&initial, &after_k));

        app.pr_groups.toggle_collapsed("Review");
        app.pr_version = app.pr_version.wrapping_add(1);
        let after_fold = app.pr_list_rows();
        assert!(!std::rc::Rc::ptr_eq(&initial, &after_fold));
    }

    #[test]
    fn list_zm_and_zr_fold_and_unfold_all_sections() {
        let mut app = app();
        app.pr_groups.assign(1, Some("Active")).unwrap();
        app.pr_groups.assign(2, Some("Waiting")).unwrap();
        assert!(!app.pr_groups.is_collapsed("Active"));
        assert!(!app.pr_groups.is_collapsed("Waiting"));

        key(&mut app, KeyCode::Char('z'));
        key(&mut app, KeyCode::Char('M'));
        assert!(app.pr_groups.is_collapsed("Active"));
        assert!(app.pr_groups.is_collapsed("Waiting"));

        key(&mut app, KeyCode::Char('z'));
        key(&mut app, KeyCode::Char('R'));
        assert!(!app.pr_groups.is_collapsed("Active"));
        assert!(!app.pr_groups.is_collapsed("Waiting"));
        assert_eq!(app.focused_pr_group(), None);
    }
}
