use super::*;
use crossterm::event::{KeyCode, KeyEvent};

pub(crate) enum SectionMode {
    /// `list_position` is set when `z` opens it from Ungrouped: Ungrouped is hidden and the cursor stays on that row.
    /// `Create` carries the same position.
    Move {
        targets: Vec<u64>,
        list_position: Option<usize>,
    },
    Manage,
    Actions(String),
    Create(Vec<u64>, Option<usize>),
    Rename(String),
    IssueUrl(String),
    Delete(String),
}

pub(crate) struct SectionPopup {
    pub mode: SectionMode,
    pub input: TextArea<'static>,
    pub index: usize,
    pub searching: bool,
    pub error: Option<String>,
}

enum Choice {
    Destination(Option<String>),
    Manage(String),
    Create,
    Rename,
    IssueUrl,
    Move(isize),
    Delete,
}

impl SectionPopup {
    fn new(mode: SectionMode) -> Self {
        Self {
            mode,
            input: TextArea::default(),
            index: 0,
            searching: false,
            error: None,
        }
    }

    pub fn text(&self) -> &str {
        self.input.lines().first().map_or("", String::as_str)
    }

    pub fn cursor(&self) -> usize {
        self.input.cursor().1
    }

    pub fn editing(&self) -> bool {
        self.searching
            || matches!(
                self.mode,
                SectionMode::Create(..) | SectionMode::Rename(_) | SectionMode::IssueUrl(_)
            )
    }

    pub fn title(&self) -> String {
        match &self.mode {
            SectionMode::Move { targets, .. } => {
                format!("Move {} PRs to section", targets.len())
            }
            SectionMode::Manage => "Sections".into(),
            SectionMode::Actions(name) => name.clone(),
            SectionMode::Create(..) => "Create section".into(),
            SectionMode::Rename(_) => "Rename section".into(),
            SectionMode::IssueUrl(_) => "Edit issue URL".into(),
            SectionMode::Delete(name) => format!("Delete {name}? PRs return to Ungrouped"),
        }
    }

    fn choices(&self, groups: &crate::types::PrGroups) -> Vec<(String, Choice)> {
        let mut choices = Vec::new();
        match &self.mode {
            SectionMode::Move { .. } | SectionMode::Manage => {
                if matches!(
                    self.mode,
                    SectionMode::Move {
                        list_position: None,
                        ..
                    }
                ) {
                    choices.push(("Ungrouped".into(), Choice::Destination(None)));
                }
                let names = groups.names().iter().map(String::as_str).chain(
                    (!groups
                        .names()
                        .iter()
                        .any(|name| name == crate::types::LATER_GROUP))
                    .then_some(crate::types::LATER_GROUP),
                );
                for name in names {
                    let action = if matches!(self.mode, SectionMode::Move { .. }) {
                        Choice::Destination(Some(name.to_string()))
                    } else {
                        Choice::Manage(name.to_string())
                    };
                    choices.push((name.to_string(), action));
                }
                let query = self.text().to_lowercase();
                choices.retain(|(label, _)| label.to_lowercase().contains(&query));
                choices.push(("+ Create section".into(), Choice::Create));
            }
            SectionMode::Actions(name) => {
                if name != crate::types::LATER_GROUP {
                    choices.push(("Rename section".into(), Choice::Rename));
                }
                choices.extend([
                    ("Edit issue URL".into(), Choice::IssueUrl),
                    ("Move section up".into(), Choice::Move(-1)),
                    ("Move section down".into(), Choice::Move(1)),
                ]);
                if name != crate::types::LATER_GROUP {
                    choices.push((
                        "Delete section (PRs return to Ungrouped)".into(),
                        Choice::Delete,
                    ));
                }
                let query = self.text().to_lowercase();
                choices.retain(|(label, _)| label.to_lowercase().contains(&query));
            }
            _ => {}
        }
        choices
    }
}

impl App {
    pub(crate) fn section_popup(&self) -> Option<&SectionPopup> {
        self.section_popup.as_ref()
    }

    pub(crate) fn section_popup_labels(&self) -> Vec<String> {
        self.section_popup.as_ref().map_or_else(Vec::new, |popup| {
            popup
                .choices(&self.pr_groups)
                .into_iter()
                .map(|(label, _)| label)
                .collect()
        })
    }

    pub(super) fn open_section_move(&mut self, targets: Vec<u64>, list_position: Option<usize>) {
        if !targets.is_empty() {
            self.section_popup = Some(SectionPopup::new(SectionMode::Move {
                targets,
                list_position,
            }));
        }
    }

    pub(super) fn open_section_manager(&mut self) {
        self.section_popup = Some(SectionPopup::new(SectionMode::Manage));
    }

    pub(super) fn open_section_actions(&mut self, name: String) {
        self.section_popup = Some(SectionPopup::new(SectionMode::Actions(name)));
    }

    pub(super) fn paste_section_input(&mut self, text: &str) {
        if let Some(popup) = self.section_popup.as_mut().filter(|popup| popup.editing()) {
            popup.input.insert_str(text.replace(['\n', '\r'], ""));
            popup.index = 0;
            popup.error = None;
        }
    }

    fn move_prs_to_section(&mut self, targets: &[u64], name: Option<&str>) -> Result<()> {
        self.assign_prs_to_section(targets, name)?;
        if !targets.is_empty() {
            self.marked_prs.clear();
        }
        Ok(())
    }

    pub(super) fn assign_prs_to_section(
        &mut self,
        targets: &[u64],
        name: Option<&str>,
    ) -> Result<()> {
        for &number in targets {
            if self.pull_requests.iter().any(|pr| {
                pr.number == number
                    && pr.owner == self.local_repo.owner
                    && pr.repo == self.local_repo.repo
                    && pr.state == crate::types::PrState::Open
            }) {
                self.pr_groups.assign(number, name)?;
            }
        }
        if !targets.is_empty() {
            self.set_flash_message(format!("Moved to {}", name.unwrap_or("Ungrouped")));
        }
        Ok(())
    }

    pub(super) fn rename_section(&mut self, name: &str, new_name: &str) -> Result<()> {
        self.pr_groups.rename(name, new_name)?;
        if self.focused_pr_group.as_deref() == Some(name) {
            self.focused_pr_group = Some(new_name.to_string());
        }
        Ok(())
    }

    pub(super) fn move_section_by(&mut self, name: &str, delta: isize) {
        self.pr_groups.move_by(name, delta);
        self.set_flash_message(format!("Moved section {name}"));
        self.save_sections();
    }

    pub(super) fn handle_section_popup_key(&mut self, key: KeyEvent) {
        let Some(mut popup) = self.section_popup.take() else {
            return;
        };
        if key.code == KeyCode::Esc {
            return;
        }
        if matches!(popup.mode, SectionMode::Delete(_)) {
            if key.code == KeyCode::Enter
                && let SectionMode::Delete(name) = &popup.mode
            {
                match self.pr_groups.remove(name) {
                    Ok(()) => {
                        self.save_sections();
                        return;
                    }
                    Err(error) => popup.error = Some(error.to_string()),
                }
            }
            self.section_popup = Some(popup);
            return;
        }
        if matches!(
            popup.mode,
            SectionMode::Create(..) | SectionMode::Rename(_) | SectionMode::IssueUrl(_)
        ) {
            if is_newline_key(key) {
                self.section_popup = Some(popup);
                return;
            }
            if key.code == KeyCode::Enter {
                let text = popup.text().trim().to_string();
                let result = match &popup.mode {
                    SectionMode::Create(targets, _) => self
                        .pr_groups
                        .create(&text)
                        .and_then(|()| self.move_prs_to_section(targets, Some(&text))),
                    SectionMode::Rename(name) => self.rename_section(name, &text),
                    SectionMode::IssueUrl(name) => self.pr_groups.set_issue_url(name, &text),
                    _ => unreachable!(),
                };
                match result {
                    Ok(()) => {
                        self.save_sections();
                        if let SectionMode::Create(_, Some(position)) = popup.mode {
                            self.select_list_position(position);
                        }
                        return;
                    }
                    Err(error) => popup.error = Some(error.to_string()),
                }
            } else {
                popup.input.input(key);
                popup.error = None;
            }
            self.section_popup = Some(popup);
            return;
        }

        let choices = popup.choices(&self.pr_groups);
        if popup.searching {
            match key.code {
                KeyCode::Tab => popup.searching = false,
                KeyCode::Up | KeyCode::Down | KeyCode::Enter => {}
                _ if is_newline_key(key) => {}
                _ => {
                    popup.input.input(key);
                    popup.index = 0;
                }
            }
            if !matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Enter) {
                self.section_popup = Some(popup);
                return;
            }
        }
        if let Some(index) = self.popup_list_target(key, popup.index, choices.len()) {
            popup.index = index;
            self.section_popup = Some(popup);
            return;
        }
        match key.code {
            KeyCode::Char('q') => return,
            KeyCode::Char('/') => popup.searching = true,
            KeyCode::Enter => {
                if let Some((_, choice)) = choices.into_iter().nth(popup.index) {
                    match choice {
                        Choice::Destination(name) => {
                            if let SectionMode::Move {
                                targets,
                                list_position,
                            } = &popup.mode
                            {
                                if let Err(error) =
                                    self.move_prs_to_section(targets, name.as_deref())
                                {
                                    popup.error = Some(error.to_string());
                                } else {
                                    self.save_sections();
                                    if let Some(position) = *list_position {
                                        self.select_list_position(position);
                                    }
                                    return;
                                }
                            }
                        }
                        Choice::Manage(name) => {
                            if !self.pr_groups.names().contains(&name) {
                                if let Err(error) = self.pr_groups.create(&name) {
                                    popup.error = Some(error.to_string());
                                    self.section_popup = Some(popup);
                                    return;
                                }
                                self.save_sections();
                            }
                            popup = SectionPopup::new(SectionMode::Actions(name));
                        }
                        Choice::Create => {
                            let text = popup.text().to_string();
                            let (targets, list_position) = match popup.mode {
                                SectionMode::Move {
                                    targets,
                                    list_position,
                                } => (targets, list_position),
                                _ => (Vec::new(), None),
                            };
                            popup = SectionPopup::new(SectionMode::Create(targets, list_position));
                            textarea_set(&mut popup.input, &text);
                            popup.input.move_cursor(ratatui_textarea::CursorMove::End);
                        }
                        action => {
                            if let SectionMode::Actions(name) = &popup.mode {
                                let name = name.clone();
                                match action {
                                    Choice::Rename => {
                                        popup =
                                            SectionPopup::new(SectionMode::Rename(name.clone()));
                                        textarea_set(&mut popup.input, &name);
                                        popup.input.move_cursor(ratatui_textarea::CursorMove::End);
                                    }
                                    Choice::IssueUrl => {
                                        popup =
                                            SectionPopup::new(SectionMode::IssueUrl(name.clone()));
                                        textarea_set(
                                            &mut popup.input,
                                            self.pr_groups.issue_url(&name).unwrap_or(""),
                                        );
                                        popup.input.move_cursor(ratatui_textarea::CursorMove::End);
                                    }
                                    Choice::Delete => {
                                        popup = SectionPopup::new(SectionMode::Delete(name))
                                    }
                                    Choice::Move(delta) => self.move_section_by(&name, delta),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        self.section_popup = Some(popup);
    }
}
