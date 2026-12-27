use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Group that `z` moves an ungrouped pull request into when no other section exists.
pub const LATER_GROUP: &str = "Later";

/// Named sections listed below the ungrouped pull requests, in `groups` order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrGroups {
    groups: Vec<String>,
    assignments: HashMap<u64, String>,
    #[serde(default)]
    collapsed: HashSet<String>,
    #[serde(default)]
    issue_urls: HashMap<String, String>,
}

impl PrGroups {
    pub fn names(&self) -> &[String] {
        &self.groups
    }

    pub fn create(&mut self, name: &str) -> anyhow::Result<()> {
        self.validate_name(name, None)?;
        self.groups.push(name.to_string());
        Ok(())
    }

    fn validate_name(&self, name: &str, current: Option<&str>) -> anyhow::Result<()> {
        anyhow::ensure!(
            !name.is_empty() && name.trim() == name && !name.chars().any(char::is_control),
            "Enter a section name without surrounding whitespace or control characters"
        );
        anyhow::ensure!(
            name.chars().count() <= 120,
            "Section names can have up to 120 characters"
        );
        anyhow::ensure!(
            !["Ungrouped", "+ Create section"]
                .iter()
                .any(|reserved| name.eq_ignore_ascii_case(reserved)),
            "This section name is reserved"
        );
        anyhow::ensure!(
            !self.groups.iter().any(|existing| {
                Some(existing.as_str()) != current && existing.to_lowercase() == name.to_lowercase()
            }) && (name == LATER_GROUP || !name.eq_ignore_ascii_case(LATER_GROUP)),
            "A section with this name already exists"
        );
        Ok(())
    }

    pub fn assign(&mut self, number: u64, group: Option<&str>) -> anyhow::Result<()> {
        if let Some(name) = group
            && !self.groups.iter().any(|existing| existing == name)
        {
            self.create(name)?;
        }
        if let Some(group) = group {
            self.assignments.insert(number, group.to_string());
        } else {
            self.assignments.remove(&number);
        }
        Ok(())
    }

    pub fn rename(&mut self, name: &str, replacement: &str) -> anyhow::Result<()> {
        anyhow::ensure!(name != LATER_GROUP, "Later cannot be renamed");
        anyhow::ensure!(replacement != LATER_GROUP, "Later is reserved");
        self.validate_name(replacement, Some(name))?;
        let position = self
            .groups
            .iter()
            .position(|group| group == name)
            .ok_or_else(|| anyhow::anyhow!("Section not found"))?;
        self.groups[position] = replacement.to_string();
        for group in self.assignments.values_mut() {
            if group == name {
                *group = replacement.to_string();
            }
        }
        if self.collapsed.remove(name) {
            self.collapsed.insert(replacement.to_string());
        }
        if let Some(url) = self.issue_urls.remove(name) {
            self.issue_urls.insert(replacement.to_string(), url);
        }
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> anyhow::Result<()> {
        anyhow::ensure!(name != LATER_GROUP, "Later cannot be deleted");
        self.groups.retain(|group| group != name);
        self.assignments.retain(|_, group| group != name);
        self.collapsed.remove(name);
        self.issue_urls.remove(name);
        Ok(())
    }

    pub fn move_by(&mut self, name: &str, delta: isize) {
        if let Some(position) = self.groups.iter().position(|group| group == name) {
            let destination = position
                .saturating_add_signed(delta)
                .min(self.groups.len() - 1);
            let group = self.groups.remove(position);
            self.groups.insert(destination, group);
        }
    }

    pub fn issue_url(&self, name: &str) -> Option<&str> {
        self.issue_urls.get(name).map(String::as_str)
    }

    pub fn set_issue_url(&mut self, name: &str, url: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.groups.iter().any(|group| group == name),
            "Section not found"
        );
        if url.is_empty() {
            self.issue_urls.remove(name);
        } else {
            let parsed = reqwest::Url::parse(url)?;
            anyhow::ensure!(
                matches!(parsed.scheme(), "https" | "http")
                    && parsed.host_str().is_some()
                    && parsed.username().is_empty()
                    && parsed.password().is_none(),
                "Enter an HTTP or HTTPS issue URL"
            );
            self.issue_urls.insert(name.to_string(), url.to_string());
        }
        Ok(())
    }

    pub fn group_of(&self, number: u64) -> Option<&str> {
        self.assignments.get(&number).map(String::as_str)
    }

    /// 0 for ungrouped pull requests, then one rank per group in display order.
    pub fn section_rank(&self, number: u64) -> usize {
        self.group_of(number)
            .and_then(|group| self.groups.iter().position(|name| name == group))
            .map_or(0, |position| position + 1)
    }

    pub fn is_collapsed(&self, group: &str) -> bool {
        self.collapsed.contains(group)
    }

    /// Folds `group` to its header, or unfolds it; returns whether it is now collapsed.
    pub fn toggle_collapsed(&mut self, group: &str) -> bool {
        if self.collapsed.remove(group) {
            return false;
        }
        self.collapsed.insert(group.to_string());
        true
    }

    pub fn assigned_numbers(&self) -> impl Iterator<Item = u64> + '_ {
        self.assignments.keys().copied()
    }

    /// Drops assignments for pull requests outside `active`; returns whether any were dropped.
    pub fn retain(&mut self, active: &HashSet<u64>) -> bool {
        self.unassign_where(|number| !active.contains(&number))
    }

    /// Drops assignments for closed pull requests; returns whether any were dropped.
    pub fn unassign_closed(&mut self, closed: &HashSet<u64>) -> bool {
        self.unassign_where(|number| closed.contains(&number))
    }

    /// Sections this empties are removed, except `Later`; sections that were already empty stay.
    fn unassign_where(&mut self, drop: impl Fn(u64) -> bool) -> bool {
        let mut left: HashSet<String> = HashSet::new();
        self.assignments.retain(|&number, group| {
            let dropped = drop(number);
            if dropped {
                left.insert(group.clone());
            }
            !dropped
        });
        if left.is_empty() {
            return false;
        }
        for name in left {
            if name != LATER_GROUP && !self.assignments.values().any(|group| *group == name) {
                let _ = self.remove(&name);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_issue_links_survive_roundtrip() {
        let json = serde_json::json!({
            "groups": ["Catalog"], "assignments": {"1": "Catalog"},
            "issue_urls": {"Catalog": "https://linear.app/team/issue/PROJ-1234"}
        });
        let groups: PrGroups = serde_json::from_value(json.clone()).unwrap();
        let restored = serde_json::to_value(groups).unwrap();
        assert_eq!(restored["issue_urls"], json["issue_urls"]);
    }

    #[test]
    fn section_rename_preserves_members_order_folding_and_link() {
        let mut groups = PrGroups::default();
        groups.assign(1, Some("Catalog")).unwrap();
        groups.assign(2, Some("Catalog")).unwrap();
        groups.assign(3, Some("Notifications")).unwrap();
        groups.toggle_collapsed("Catalog");
        groups
            .set_issue_url("Catalog", "https://linear.app/team/issue/PROJ-1234")
            .unwrap();
        groups.rename("Catalog", "Catalog API").unwrap();
        assert_eq!(groups.group_of(1), Some("Catalog API"));
        assert_eq!(groups.group_of(2), Some("Catalog API"));
        assert_eq!(groups.section_rank(1), 1);
        assert!(groups.is_collapsed("Catalog API"));
        assert!(!groups.is_collapsed("Catalog"));
        assert_eq!(
            groups.issue_url("Catalog API"),
            Some("https://linear.app/team/issue/PROJ-1234")
        );
        let restored: PrGroups =
            serde_json::from_str(&serde_json::to_string(&groups).unwrap()).unwrap();
        assert_eq!(restored, groups);
    }

    #[test]
    fn section_assignment_is_idempotent_and_deletion_returns_members_to_ungrouped() {
        let mut groups = PrGroups::default();
        for _ in 0..2 {
            groups.assign(1, Some("Devices")).unwrap();
        }
        groups.assign(2, Some("Devices")).unwrap();
        groups.assign(3, Some("Notifications")).unwrap();
        assert_eq!(groups.group_of(1), Some("Devices"));
        groups.assign(1, None).unwrap();
        assert_eq!(groups.group_of(1), None);
        groups.move_by("Notifications", -1);
        assert_eq!(groups.section_rank(3), 1);
        groups.toggle_collapsed("Devices");
        groups
            .set_issue_url("Devices", "https://github.com/owner/repo/issues/1")
            .unwrap();
        groups.remove("Devices").unwrap();
        assert_eq!(groups.group_of(2), None);
        assert_eq!(groups.group_of(3), Some("Notifications"));
        assert!(!groups.is_collapsed("Devices"));
        assert_eq!(groups.issue_url("Devices"), None);
    }

    #[test]
    fn section_names_reject_collisions_and_reserve_later() {
        let mut groups = PrGroups::default();
        groups.create("Devices").unwrap();
        for name in [
            "",
            " ",
            " Devices",
            "Devices",
            "devices",
            "a\nb",
            "later",
            "Ungrouped",
            "+ Create section",
        ] {
            assert!(groups.create(name).is_err(), "{name:?}");
        }
        groups.assign(1, Some(LATER_GROUP)).unwrap();
        let before = groups.clone();
        assert!(groups.rename("Devices", LATER_GROUP).is_err());
        assert!(groups.rename(LATER_GROUP, "Waiting").is_err());
        assert!(groups.remove(LATER_GROUP).is_err());
        assert_eq!(groups, before);
    }

    #[test]
    fn section_issue_url_rejects_non_web_links_and_can_be_removed() {
        let mut groups = PrGroups::default();
        groups.create("Devices").unwrap();
        for url in [
            "file:///tmp/issue",
            "javascript:alert(1)",
            "https://user:pass@example.com",
            "invalid",
        ] {
            assert!(groups.set_issue_url("Devices", url).is_err());
        }
        groups
            .set_issue_url("Devices", "https://example.com/issue/1")
            .unwrap();
        groups.set_issue_url("Devices", "").unwrap();
        assert_eq!(groups.issue_url("Devices"), None);
    }

    #[test]
    fn section_rank_puts_ungrouped_first_and_groups_in_their_order() {
        let mut groups = PrGroups::default();
        groups.assign(1, Some("Later")).unwrap();
        groups.assign(2, Some("Waiting CI")).unwrap();

        assert_eq!(groups.section_rank(3), 0);
        assert_eq!(groups.section_rank(1), 1);
        assert_eq!(groups.section_rank(2), 2);
    }

    #[test]
    fn group_order_survives_its_last_pr_leaving() {
        let mut groups = PrGroups::default();
        groups.assign(1, Some("Later")).unwrap();
        groups.assign(2, Some("Waiting CI")).unwrap();
        groups.assign(1, None).unwrap();
        groups.assign(3, Some("Later")).unwrap();

        assert_eq!(groups.section_rank(3), 1);
        assert_eq!(groups.section_rank(2), 2);
    }

    #[test]
    fn retain_drops_prs_that_are_no_longer_open() {
        let mut groups = PrGroups::default();
        groups.assign(1, Some(LATER_GROUP)).unwrap();
        groups.assign(2, Some(LATER_GROUP)).unwrap();

        assert!(groups.retain(&HashSet::from([2])));
        assert_eq!(groups.group_of(1), None);
        assert_eq!(groups.group_of(2), Some(LATER_GROUP));
        assert!(!groups.retain(&HashSet::from([2])));
    }

    #[test]
    fn unassigning_closed_prs_removes_only_the_sections_it_empties() {
        let mut groups = PrGroups::default();
        groups.assign(1, Some("Devices")).unwrap();
        groups.assign(2, Some("Notifications")).unwrap();
        groups.assign(3, Some("Notifications")).unwrap();
        groups.assign(4, Some(LATER_GROUP)).unwrap();
        groups.create("Planned").unwrap();
        groups.toggle_collapsed("Devices");
        groups
            .set_issue_url("Devices", "https://example.com/issue/1")
            .unwrap();

        assert!(groups.unassign_closed(&HashSet::from([1, 2, 4])));

        assert_eq!(groups.names(), ["Notifications", LATER_GROUP, "Planned"]);
        assert_eq!(groups.group_of(3), Some("Notifications"));
        assert!(!groups.is_collapsed("Devices"));
        assert_eq!(groups.issue_url("Devices"), None);
        assert!(!groups.unassign_closed(&HashSet::from([1, 2, 4])));
    }

    #[test]
    fn retain_removes_sections_whose_last_pr_closed() {
        let mut groups = PrGroups::default();
        groups.assign(1, Some("Devices")).unwrap();
        groups.assign(2, Some("Notifications")).unwrap();

        assert!(groups.retain(&HashSet::from([2])));
        assert_eq!(groups.names(), ["Notifications"]);
    }

    #[test]
    fn assigned_numbers_lists_every_sectioned_pr() {
        let mut groups = PrGroups::default();
        groups.assign(1, Some("Devices")).unwrap();
        groups.assign(2, Some(LATER_GROUP)).unwrap();

        let mut numbers: Vec<u64> = groups.assigned_numbers().collect();
        numbers.sort_unstable();
        assert_eq!(numbers, [1, 2]);
    }

    #[test]
    fn toggle_collapsed_folds_and_unfolds_a_group() {
        let mut groups = PrGroups::default();

        assert!(groups.toggle_collapsed(LATER_GROUP));
        assert!(groups.is_collapsed(LATER_GROUP));
        assert!(!groups.is_collapsed("Waiting CI"));

        assert!(!groups.toggle_collapsed(LATER_GROUP));
        assert!(!groups.is_collapsed(LATER_GROUP));
    }

    #[test]
    fn json_without_collapsed_groups_still_loads() {
        let groups: PrGroups =
            serde_json::from_str(r#"{"groups":["Later"],"assignments":{"1":"Later"}}"#).unwrap();

        assert_eq!(groups.group_of(1), Some(LATER_GROUP));
        assert!(!groups.is_collapsed(LATER_GROUP));
    }

    #[test]
    fn json_keeps_group_order_and_assignments() {
        let mut groups = PrGroups::default();
        groups.assign(1, Some("Later")).unwrap();
        groups.assign(2, Some("Waiting CI")).unwrap();
        groups.toggle_collapsed("Later");

        let json = serde_json::to_string(&groups).unwrap();
        let restored: PrGroups = serde_json::from_str(&json).unwrap();

        assert_eq!(restored, groups);
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        #[derive(Clone, Debug)]
        enum Op {
            Create(String),
            Assign(u64, Option<String>),
            Rename(String, String),
            Remove(String),
            MoveBy(String, isize),
            ToggleCollapsed(String),
            Retain(Vec<u64>),
            UnassignClosed(Vec<u64>),
        }

        fn name_strategy() -> impl Strategy<Value = String> {
            prop_oneof![
                Just(LATER_GROUP.to_string()),
                Just("later".to_string()),
                Just("Ungrouped".to_string()),
                Just("Alpha".to_string()),
                Just("alpha".to_string()),
                Just("Beta".to_string()),
                Just("Gamma".to_string()),
                Just("  padded  ".to_string()),
            ]
        }

        fn op_strategy() -> impl Strategy<Value = Op> {
            prop_oneof![
                name_strategy().prop_map(Op::Create),
                (1u64..=8, prop::option::of(name_strategy())).prop_map(|(n, g)| Op::Assign(n, g)),
                (name_strategy(), name_strategy()).prop_map(|(a, b)| Op::Rename(a, b)),
                name_strategy().prop_map(Op::Remove),
                (name_strategy(), -5isize..=5).prop_map(|(n, d)| Op::MoveBy(n, d)),
                name_strategy().prop_map(Op::ToggleCollapsed),
                prop::collection::vec(1u64..=8, 0..6).prop_map(Op::Retain),
                prop::collection::vec(1u64..=8, 0..6).prop_map(Op::UnassignClosed),
            ]
        }

        proptest! {
            #[test]
            fn pr_groups_state_machine_preserves_invariants(
                ops in prop::collection::vec(op_strategy(), 1..50),
            ) {
                let mut groups = PrGroups::default();

                for op in ops {
                    match op {
                        Op::Create(name) => {
                            let _ = groups.create(&name);
                        }
                        Op::Assign(num, group) => {
                            let _ = groups.assign(num, group.as_deref());
                        }
                        Op::Rename(from, to) => {
                            let res = groups.rename(&from, &to);
                            if from == LATER_GROUP || to == LATER_GROUP {
                                prop_assert!(res.is_err());
                            }
                        }
                        Op::Remove(name) => {
                            let res = groups.remove(&name);
                            if name == LATER_GROUP {
                                prop_assert!(res.is_err());
                            }
                        }
                        Op::MoveBy(name, delta) => {
                            groups.move_by(&name, delta);
                        }
                        Op::ToggleCollapsed(name) => {
                            let before = groups.is_collapsed(&name);
                            let after = groups.toggle_collapsed(&name);
                            prop_assert_eq!(after, !before);
                        }
                        Op::Retain(active) => {
                            let set: HashSet<u64> = active.into_iter().collect();
                            groups.retain(&set);
                            for num in groups.assigned_numbers() {
                                prop_assert!(set.contains(&num));
                            }
                        }
                        Op::UnassignClosed(closed) => {
                            let set: HashSet<u64> = closed.into_iter().collect();
                            groups.unassign_closed(&set);
                            for num in groups.assigned_numbers() {
                                prop_assert!(!set.contains(&num));
                            }
                        }
                    }

                    // Invariant 1: Case-insensitive unique group names.
                    let lowered: HashSet<String> =
                        groups.names().iter().map(|s| s.to_lowercase()).collect();
                    prop_assert_eq!(lowered.len(), groups.names().len());

                    // Invariant 2: Every assignment points to an existing group and matches section_rank.
                    for num in 1u64..=8 {
                        match groups.group_of(num) {
                            None => prop_assert_eq!(groups.section_rank(num), 0),
                            Some(name) => {
                                let rank = groups.section_rank(num);
                                prop_assert!(rank >= 1 && rank <= groups.names().len());
                                prop_assert_eq!(groups.names()[rank - 1].as_str(), name);
                            }
                        }
                    }
                }

                // Invariant 3: JSON roundtrip preserves exact state.
                let json = serde_json::to_string(&groups).unwrap();
                let restored: PrGroups = serde_json::from_str(&json).unwrap();
                prop_assert_eq!(restored, groups);
            }
        }
    }
}
