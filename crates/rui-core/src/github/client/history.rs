use anyhow::Result;

use super::{PrCache, PrListFetch};

pub(super) fn refresh_pr_history_pages(
    cache: Option<PrCache>,
    full_refresh: bool,
    fetch: impl FnOnce(Option<u64>, &mut dyn FnMut(&[crate::types::PullRequest])) -> Result<PrListFetch>,
    mut save: impl FnMut(&PrListFetch, bool),
    mut progress: impl FnMut(&[crate::types::PullRequest]),
) -> Result<PrListFetch> {
    let checkpoint = cache.as_ref().map_or(0, |cache| cache.fetched_at);
    let mut visible_by_key: std::collections::HashMap<_, _> = cache
        .as_ref()
        .into_iter()
        .flat_map(|cache| cache.prs.iter().cloned())
        .map(|pr| ((pr.owner.clone(), pr.repo.clone(), pr.number), pr))
        .collect();
    if let Some(cache) = cache.as_ref()
        && !cache.prs.is_empty()
    {
        progress(&cache.prs);
    }
    let mut complete = false;
    let result = refresh_pr_history(if full_refresh { None } else { cache }, |since| {
        let result = fetch(since, &mut |page| {
            merge_pr_history_map(&mut visible_by_key, page);
            let visible = sorted_pr_history_values(&visible_by_key);
            progress(&visible);
            save(
                &PrListFetch {
                    prs: visible,
                    fetched_at: checkpoint,
                    scope: crate::types::PrListScope::Mine,
                    rate_limit: None,
                },
                false,
            );
        })?;
        // A truncated delta must be retried from the same checkpoint.
        complete = since.is_none() || result.prs.len() < 1_000;
        Ok(result)
    })?;
    if complete {
        save(&result, true);
    }
    Ok(result)
}

fn merge_pr_history_map(
    by_key: &mut std::collections::HashMap<(String, String, u64), crate::types::PullRequest>,
    page: &[crate::types::PullRequest],
) {
    for mut pr in page.iter().cloned() {
        let key = (pr.owner.clone(), pr.repo.clone(), pr.number);
        if let Some(cached) = by_key.get(&key) {
            pr.preserve_details_from(cached);
        }
        by_key.insert(key, pr);
    }
}

fn sorted_pr_history_values(
    by_key: &std::collections::HashMap<(String, String, u64), crate::types::PullRequest>,
) -> Vec<crate::types::PullRequest> {
    let mut prs: Vec<_> = by_key.values().cloned().collect();
    prs.sort_by(|a, b| {
        b.effective_updated_at()
            .cmp(a.effective_updated_at())
            .then_with(|| b.number.cmp(&a.number))
    });
    prs
}

fn merge_pr_history(prs: &mut Vec<crate::types::PullRequest>, page: &[crate::types::PullRequest]) {
    let mut by_key: std::collections::HashMap<_, _> = std::mem::take(prs)
        .into_iter()
        .map(|pr| ((pr.owner.clone(), pr.repo.clone(), pr.number), pr))
        .collect();
    merge_pr_history_map(&mut by_key, page);
    *prs = by_key.into_values().collect();
    prs.sort_by(|a, b| {
        b.effective_updated_at()
            .cmp(a.effective_updated_at())
            .then_with(|| b.number.cmp(&a.number))
    });
}

pub(super) fn refresh_pr_history(
    cache: Option<PrCache>,
    fetch: impl FnOnce(Option<u64>) -> Result<PrListFetch>,
) -> Result<PrListFetch> {
    let since = cache
        .as_ref()
        .filter(|cache| cache.fetched_at != 0)
        .map(|cache| cache.fetched_at.saturating_sub(5 * 60));
    let mut result = fetch(since)?;
    let mut prs = cache.map_or_else(Vec::new, |cache| cache.prs);
    merge_pr_history(&mut prs, &result.prs);
    result.prs = prs;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{PrListScope, PrState, PullRequest};

    fn pr(number: u64, updated_at: &str) -> PullRequest {
        let mut pr = PullRequest::for_test("owner", "repo", number);
        pr.updated_at = updated_at.into();
        pr
    }

    fn cache(prs: Vec<PullRequest>) -> PrCache {
        PrCache {
            prs,
            fetched_at: 1_000,
            scope: PrListScope::Mine,
            local_mutations: Vec::new(),
        }
    }

    fn fetched(prs: Vec<PullRequest>) -> PrListFetch {
        PrListFetch {
            prs,
            fetched_at: 2_000,
            scope: PrListScope::Mine,
            rate_limit: None,
        }
    }

    #[test]
    fn pr_history_refresh_overlaps_checkpoint_and_merges_changed_and_created_prs() {
        let cached = cache(vec![pr(1, "a"), pr(2, "b")]);
        let mut merged = pr(2, "c");
        merged.state = PrState::Merged;
        let result = refresh_pr_history(Some(cached), |since| {
            assert_eq!(since, Some(700));
            Ok(fetched(vec![merged, pr(3, "d")]))
        })
        .unwrap();
        assert_eq!(
            result.prs.iter().map(|pr| pr.number).collect::<Vec<_>>(),
            vec![3, 2, 1]
        );
        assert_eq!(result.prs[1].state, PrState::Merged);
        assert_eq!(result.fetched_at, 2_000);
    }

    #[test]
    fn pr_history_refresh_preserves_history_when_nothing_changed() {
        let result =
            refresh_pr_history(Some(cache(vec![pr(1, "a")])), |_| Ok(fetched(Vec::new()))).unwrap();
        assert_eq!(result.prs.len(), 1);
    }

    #[test]
    fn pr_history_refresh_deduplicates_prs_seen_on_multiple_pages() {
        let result =
            refresh_pr_history(None, |_| Ok(fetched(vec![pr(1, "a"), pr(1, "a")]))).unwrap();
        assert_eq!(result.prs.len(), 1);
    }

    #[test]
    fn pr_history_refresh_without_cache_fetches_the_whole_history() {
        let result = refresh_pr_history(None, |since| {
            assert_eq!(since, None);
            Ok(fetched(vec![pr(1, "a")]))
        })
        .unwrap();
        assert_eq!(result.prs.len(), 1);
    }

    #[test]
    fn pr_history_pages_are_saved_and_visible_before_a_later_page_fails() {
        let saved = std::cell::RefCell::new(Vec::new());
        let visible = std::cell::RefCell::new(Vec::new());
        let result = refresh_pr_history_pages(
            Some(cache(vec![pr(1, "a")])),
            true,
            |since, page| {
                assert_eq!(since, None);
                page(&[pr(2, "b")]);
                assert_eq!(visible.borrow().last().unwrap(), &vec![2, 1]);
                assert_eq!(saved.borrow().last().unwrap(), &(1_000, 2));
                anyhow::bail!("second page failed")
            },
            |result, _| {
                saved
                    .borrow_mut()
                    .push((result.fetched_at, result.prs.len()))
            },
            |prs| {
                visible
                    .borrow_mut()
                    .push(prs.iter().map(|pr| pr.number).collect::<Vec<_>>())
            },
        );
        assert!(result.is_err());
        assert!(
            saved
                .borrow()
                .iter()
                .all(|(checkpoint, _)| *checkpoint == 1_000)
        );
    }

    #[test]
    fn pr_history_pages_advance_checkpoint_only_after_completion() {
        let saved = std::cell::RefCell::new(Vec::new());
        refresh_pr_history_pages(
            None,
            false,
            |since, page| {
                assert_eq!(since, None);
                page(&[pr(1, "a")]);
                assert_eq!(*saved.borrow(), vec![0]);
                Ok(fetched(vec![pr(1, "a")]))
            },
            |result, _| saved.borrow_mut().push(result.fetched_at),
            |_| {},
        )
        .unwrap();
        assert_eq!(*saved.borrow(), vec![0, 2_000]);
    }

    #[test]
    fn pr_history_truncated_delta_does_not_advance_checkpoint() {
        let saved = std::cell::RefCell::new(Vec::new());
        let result = refresh_pr_history_pages(
            Some(cache(vec![pr(1, "a")])),
            false,
            |_, page| {
                let result = fetched((2..1_002).map(|number| pr(number, "b")).collect());
                page(&result.prs);
                Ok(result)
            },
            |result, _| saved.borrow_mut().push(result.fetched_at),
            |_| {},
        )
        .unwrap();
        assert_eq!(result.prs.len(), 1_001);
        assert_eq!(*saved.borrow(), vec![1_000]);
    }

    #[test]
    fn pr_history_partial_cache_fetches_from_the_beginning() {
        let mut partial = cache(vec![pr(1, "a")]);
        partial.fetched_at = 0;
        refresh_pr_history(Some(partial), |since| {
            assert_eq!(since, None);
            Ok(fetched(vec![pr(2, "b")]))
        })
        .unwrap();
    }

    #[test]
    fn pr_history_refresh_preserves_hydrated_details_only_for_the_same_revision() {
        for updated_at in ["a", "b"] {
            let mut detailed = pr(1, "a");
            detailed.details_hydrated = true;
            detailed.body = "description".into();
            detailed.changed_files = 42;
            let result = refresh_pr_history(Some(cache(vec![detailed])), |_| {
                Ok(fetched(vec![pr(1, updated_at)]))
            })
            .unwrap();
            assert_eq!(result.prs[0].details_hydrated, updated_at == "a");
            assert_eq!(
                result.prs[0].changed_files,
                if updated_at == "a" { 42 } else { 0 }
            );
        }
    }

    #[test]
    fn pr_history_refresh_propagates_failure() {
        assert!(
            refresh_pr_history(Some(cache(vec![pr(1, "a")])), |_| {
                anyhow::bail!("network failure")
            })
            .is_err()
        );
    }

    #[test]
    fn pr_history_merge_sorts_closed_prs_by_closed_at() {
        let mut old_closed = pr(36601, "2026-12-12T01:22:17Z");
        old_closed.state = PrState::Closed;
        old_closed.closed_at = Some("2026-10-07T12:25:33Z".into());

        let mut recent_merged = pr(42015, "2026-12-11T14:07:31Z");
        recent_merged.state = PrState::Merged;
        recent_merged.closed_at = Some("2026-12-11T14:07:27Z".into());

        let result = refresh_pr_history(Some(cache(vec![recent_merged])), |_| {
            Ok(fetched(vec![old_closed]))
        })
        .unwrap();

        let numbers: Vec<u64> = result.prs.iter().map(|pr| pr.number).collect();
        assert_eq!(numbers, vec![42015, 36601]);
    }
}
