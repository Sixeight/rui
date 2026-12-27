use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use similar::{Algorithm, TextDiffConfig};

use crate::pipeline::tokenize::tokenize_for_diff_into;
use crate::types::{DiffFile, DiffHunk, DiffLine, DiffWalkKind, walk_diff};

const MIN_LINE_LEN_FOR_MOVE: usize = 4;
const MODIFIED_SOURCE_MOVE_MAX_LOCAL_SIMILARITY: f64 = 0.45;

#[derive(Debug, Clone)]
pub struct MovedPair {
    pub partner_file_index: usize,
    pub partner_line: u64,
    pub partner_diff_idx: usize,
}

#[derive(Debug, Clone)]
pub struct MovedBlock {
    pub partner_file_index: usize,
    pub partner_start_line: u64,
    pub partner_end_line: u64,
    pub line_count: usize,
    pub similarity_percent: u8,
}

#[derive(Debug, Clone)]
pub struct MovedCodeMap {
    moved: HashSet<(usize, usize)>,            // (file_index, diff_idx)
    pairs: HashMap<(usize, usize), MovedPair>, // (file_index, diff_idx) → partner
    blocks: HashMap<(usize, usize), MovedBlock>,
    /// The same detection run over whitespace-filtered hunks.
    ///
    /// `diff_idx` is a position in the rendered line sequence, and filtering
    /// renumbers it, so the marks from the unfiltered run address the wrong
    /// lines once ignore-whitespace is on. `None` when filtering changes
    /// nothing, in which case the two are the same map.
    whitespace_filtered: Option<Box<MovedCodeMap>>,
}

impl MovedCodeMap {
    pub fn empty() -> Self {
        Self {
            moved: HashSet::new(),
            pairs: HashMap::new(),
            blocks: HashMap::new(),
            whitespace_filtered: None,
        }
    }

    /// The map whose `diff_idx` values match the hunks actually being rendered.
    pub fn for_whitespace_mode(&self, ignore_whitespace: bool) -> &Self {
        match self.whitespace_filtered {
            Some(ref filtered) if ignore_whitespace => filtered,
            _ => self,
        }
    }

    /// Standalone copy of the variant for `ignore_whitespace`.
    ///
    /// Cloning the map directly would drag the other variant along with it,
    /// and annotation clones this per file.
    pub fn clone_for_whitespace_mode(&self, ignore_whitespace: bool) -> Self {
        let source = self.for_whitespace_mode(ignore_whitespace);
        Self {
            moved: source.moved.clone(),
            pairs: source.pairs.clone(),
            blocks: source.blocks.clone(),
            whitespace_filtered: None,
        }
    }

    pub fn clone_for_file(&self, file_index: usize, ignore_whitespace: bool) -> Self {
        let source = self.for_whitespace_mode(ignore_whitespace);
        if source.moved.iter().all(|(file, _)| *file == file_index)
            && source.pairs.keys().all(|(file, _)| *file == file_index)
            && source.blocks.keys().all(|(file, _)| *file == file_index)
        {
            return source.clone_for_whitespace_mode(false);
        }
        Self {
            moved: source
                .moved
                .iter()
                .filter(|(file, _)| *file == file_index)
                .copied()
                .collect(),
            pairs: source
                .pairs
                .iter()
                .filter(|((file, _), _)| *file == file_index)
                .map(|(key, value)| (*key, value.clone()))
                .collect(),
            blocks: source
                .blocks
                .iter()
                .filter(|((file, _), _)| *file == file_index)
                .map(|(key, value)| (*key, value.clone()))
                .collect(),
            whitespace_filtered: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.moved.is_empty()
    }

    pub fn moved_line_count(&self, file_index: usize) -> usize {
        self.moved
            .iter()
            .filter(|(file, _)| *file == file_index)
            .count()
    }

    /// Blocks that start in this file, in diff order.
    pub fn blocks_in_file(&self, file_index: usize) -> Vec<&MovedBlock> {
        let mut blocks: Vec<_> = self
            .blocks
            .iter()
            .filter(|((file, _), _)| *file == file_index)
            .collect();
        blocks.sort_by_key(|((_, diff_idx), _)| *diff_idx);
        blocks.into_iter().map(|(_, block)| block).collect()
    }

    pub fn is_moved(&self, file_index: usize, diff_idx: usize) -> bool {
        self.moved.contains(&(file_index, diff_idx))
    }

    pub fn partner(&self, file_index: usize, diff_idx: usize) -> Option<&MovedPair> {
        self.pairs.get(&(file_index, diff_idx))
    }

    pub fn block(&self, file_index: usize, diff_idx: usize) -> Option<&MovedBlock> {
        self.blocks.get(&(file_index, diff_idx))
    }

    /// Union-find representatives for files linked by cross-file moved pairs.
    /// Same-file moves are ignored. Isolated files are their own representative.
    pub fn related_representatives(&self, file_count: usize) -> Vec<usize> {
        let mut parent: Vec<usize> = (0..file_count).collect();

        fn find(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]];
                i = parent[i];
            }
            i
        }

        fn union(parent: &mut [usize], a: usize, b: usize) {
            let ra = find(parent, a);
            let rb = find(parent, b);
            if ra != rb {
                parent[rb] = ra;
            }
        }

        for ((fi, _), pair) in &self.pairs {
            if *fi == pair.partner_file_index {
                continue;
            }
            if *fi >= file_count || pair.partner_file_index >= file_count {
                continue;
            }
            union(&mut parent, *fi, pair.partner_file_index);
        }

        for i in 0..file_count {
            let _ = find(&mut parent, i);
        }
        parent
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct LineId {
    file_index: usize,
    diff_idx: usize,
}

/// Lines this short are never matched as moved, so they carry no move signal.
pub fn is_too_short_to_move(content: &str) -> bool {
    normalize(content).len() < MIN_LINE_LEN_FOR_MOVE
}

fn normalize(s: &str) -> Cow<'_, str> {
    let mut tokens = s.split_whitespace();
    let Some(first) = tokens.next() else {
        return Cow::Borrowed("");
    };
    if first.len() == s.len() {
        return Cow::Borrowed(s);
    }
    let mut result = String::with_capacity(s.len());
    result.push_str(first);
    for token in tokens {
        result.push(' ');
        result.push_str(token);
    }
    Cow::Owned(result)
}

fn hash_line(s: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

type SimilarityCache<'a> = HashMap<(Vec<&'a str>, Vec<&'a str>), f64>;

pub fn detect_moved_code(files: &[DiffFile], min_block_size: usize) -> MovedCodeMap {
    let mut similarity_cache = HashMap::new();
    let mut map = detect_moved_code_in(
        &mut files.iter().map(|file| file.hunks.as_slice()),
        min_block_size,
        &mut similarity_cache,
    );

    // Rendering with ignore-whitespace on feeds annotation a filtered copy of
    // the hunks, which renumbers diff_idx. Detect against that copy too rather
    // than mark whatever line happens to land on the old index.
    let filtered_hunks: Vec<Vec<DiffHunk>> = files
        .iter()
        .map(|file| crate::types::filter_whitespace_hunks(&file.hunks))
        .collect();
    let changed = filtered_hunks
        .iter()
        .zip(files.iter())
        .any(|(hunks, file)| *hunks != file.hunks);
    if changed {
        map.whitespace_filtered = Some(Box::new(detect_moved_code_in(
            &mut filtered_hunks.iter().map(Vec::as_slice),
            min_block_size,
            &mut similarity_cache,
        )));
    }
    drop(similarity_cache);
    map
}

fn detect_moved_code_in<'a>(
    hunks_by_file: &mut dyn Iterator<Item = &'a [DiffHunk]>,
    min_block_size: usize,
    similarity_cache: &mut SimilarityCache<'a>,
) -> MovedCodeMap {
    // Phase 1: Collect removed/added lines with normalized content hash
    let mut removed_by_hash: HashMap<u64, Vec<LineId>> = HashMap::new();
    let mut added_by_hash: HashMap<u64, Vec<LineId>> = HashMap::new();
    let mut hash_map: HashMap<LineId, u64> = HashMap::new();

    // Adjacency maps: next consecutive removed/added line within same file
    let mut removed_next: HashMap<LineId, LineId> = HashMap::new();
    let mut added_next: HashMap<LineId, LineId> = HashMap::new();

    // Per-file sorted list of context line diff_idx (for same-file move validation)
    let mut context_positions: HashMap<usize, Vec<usize>> = HashMap::new();

    // Track display line numbers for partner display
    let mut line_numbers: HashMap<LineId, u64> = HashMap::new();
    // Position among the lines long enough to match, per file and side, so
    // spans and gaps ignore the short lines move detection skips.
    let mut ordinals: HashMap<LineId, usize> = HashMap::new();
    let mut next_ordinal: HashMap<(usize, bool), usize> = HashMap::new();

    for (file_index, hunks) in hunks_by_file.enumerate() {
        let walk_items: Vec<_> = walk_diff(hunks).collect();
        let mut i = 0;

        while i < walk_items.len() {
            let item = &walk_items[i];
            match &item.kind {
                DiffWalkKind::Line(DiffLine::Context(_) | DiffLine::Header(_)) => {
                    context_positions
                        .entry(file_index)
                        .or_default()
                        .push(item.diff_idx);
                    i += 1;
                }
                DiffWalkKind::HunkHeader => {
                    i += 1;
                }
                DiffWalkKind::Line(DiffLine::Removed(_) | DiffLine::Added(_)) => {
                    let region_start = i;
                    let mut has_removed = false;
                    let mut has_added = false;
                    while i < walk_items.len() {
                        match walk_items[i].kind {
                            DiffWalkKind::Line(DiffLine::Removed(_)) => has_removed = true,
                            DiffWalkKind::Line(DiffLine::Added(_)) => has_added = true,
                            _ => break,
                        }
                        i += 1;
                    }
                    let cache_region = has_removed && has_added;

                    let mut removed_region: Vec<(LineId, u64)> = Vec::new();
                    let mut removed_norms = Vec::new();
                    let mut removed_contents = Vec::new();
                    let mut added_region: Vec<(LineId, u64)> = Vec::new();
                    let mut added_norms = Vec::new();
                    let mut added_contents = Vec::new();

                    for region_item in &walk_items[region_start..i] {
                        let id = LineId {
                            file_index,
                            diff_idx: region_item.diff_idx,
                        };

                        match &region_item.kind {
                            DiffWalkKind::Line(DiffLine::Removed(content)) => {
                                let norm = normalize(content);
                                if norm.len() < MIN_LINE_LEN_FOR_MOVE {
                                    continue;
                                }
                                line_numbers.insert(id, region_item.old_line);
                                let ordinal = next_ordinal.entry((file_index, true)).or_default();
                                ordinals.insert(id, *ordinal);
                                *ordinal += 1;
                                removed_region.push((id, hash_line(&norm)));
                                removed_norms.push(norm);
                                if cache_region {
                                    removed_contents.push(content.as_str());
                                }
                            }
                            DiffWalkKind::Line(DiffLine::Added(content)) => {
                                let norm = normalize(content);
                                if norm.len() < MIN_LINE_LEN_FOR_MOVE {
                                    continue;
                                }
                                line_numbers.insert(id, region_item.new_line);
                                let ordinal = next_ordinal.entry((file_index, false)).or_default();
                                ordinals.insert(id, *ordinal);
                                *ordinal += 1;
                                added_region.push((id, hash_line(&norm)));
                                added_norms.push(norm);
                                if cache_region {
                                    added_contents.push(content.as_str());
                                }
                            }
                            _ => unreachable!(),
                        }
                    }

                    let local_similarity = if removed_norms.is_empty() || added_norms.is_empty() {
                        0.0
                    } else {
                        *similarity_cache
                            .entry((removed_contents, added_contents))
                            .or_insert_with(|| block_similarity(&removed_norms, &added_norms))
                    };
                    if added_region.is_empty()
                        || local_similarity < MODIFIED_SOURCE_MOVE_MAX_LOCAL_SIMILARITY
                    {
                        flush_pending_removed(
                            &mut removed_region,
                            &mut removed_by_hash,
                            &mut hash_map,
                            &mut removed_next,
                        );
                    }
                    flush_pending_added(
                        &mut added_region,
                        &mut added_by_hash,
                        &mut hash_map,
                        &mut added_next,
                    );
                }
            }
        }
    }

    // Phase 2: Match blocks
    let mut moved = HashSet::new();
    let mut pairs: HashMap<(usize, usize), MovedPair> = HashMap::new();
    let mut blocks: HashMap<(usize, usize), MovedBlock> = HashMap::new();
    let mut used_removed: HashSet<LineId> = HashSet::new();
    let mut used_added: HashSet<LineId> = HashSet::new();
    let mut exact_blocks: Vec<Vec<(LineId, LineId)>> = Vec::new();

    // Walk removed lines in diff order so each block grows from its first
    // line; hash-map order could start one mid-run and drop the lines above.
    let mut removed_starts: Vec<(LineId, u64)> = removed_by_hash
        .iter()
        .flat_map(|(hash, ids)| ids.iter().map(move |id| (*id, *hash)))
        .collect();
    removed_starts.sort_by_key(|(id, _)| (id.file_index, id.diff_idx));

    for (rem_start, hash) in removed_starts {
        let Some(add_ids) = added_by_hash.get(&hash) else {
            continue;
        };
        if used_removed.contains(&rem_start) {
            continue;
        }
        for &add_start in add_ids {
            if used_added.contains(&add_start) {
                continue;
            }
            if rem_start == add_start {
                continue;
            }
            if rem_start.file_index == add_start.file_index {
                let lo = rem_start.diff_idx.min(add_start.diff_idx);
                let hi = rem_start.diff_idx.max(add_start.diff_idx);
                let has_context = context_positions
                    .get(&rem_start.file_index)
                    .is_some_and(|pos| {
                        let start = pos.partition_point(|&p| p <= lo);
                        start < pos.len() && pos[start] < hi
                    });
                if !has_context {
                    continue;
                }
            }

            // Extend block forward using hash comparison
            let block = extend_block(
                rem_start,
                add_start,
                min_block_size,
                &removed_next,
                &added_next,
                &hash_map,
                &used_removed,
                &used_added,
            );

            if block.len() >= min_block_size {
                for &(r, a) in &block {
                    moved.insert((r.file_index, r.diff_idx));
                    moved.insert((a.file_index, a.diff_idx));
                    pairs.insert(
                        (r.file_index, r.diff_idx),
                        MovedPair {
                            partner_file_index: a.file_index,
                            partner_line: line_numbers.get(&a).copied().unwrap_or(0),
                            partner_diff_idx: a.diff_idx,
                        },
                    );
                    pairs.insert(
                        (a.file_index, a.diff_idx),
                        MovedPair {
                            partner_file_index: r.file_index,
                            partner_line: line_numbers.get(&r).copied().unwrap_or(0),
                            partner_diff_idx: r.diff_idx,
                        },
                    );
                    used_removed.insert(r);
                    used_added.insert(a);
                }
                exact_blocks.push(block);
                break;
            }
        }
    }

    for span in merge_nearby_blocks(exact_blocks, &ordinals, &context_positions) {
        record_span(&span, &line_numbers, &mut blocks);
    }

    MovedCodeMap {
        moved,
        pairs,
        blocks,
        whitespace_filtered: None,
    }
}

/// Changed lines allowed between two exact blocks that still read as one move.
const MAX_EDIT_GAP_IN_MOVE: usize = 2;

/// Consecutive exact blocks of one move, with the edited lines between them.
/// Lengths count only lines long enough to match.
struct MovedSpan {
    first: (LineId, LineId),
    last: (LineId, LineId),
    matched: usize,
    removed_len: usize,
    added_len: usize,
}

impl MovedSpan {
    fn removed_len(&self) -> usize {
        self.removed_len
    }

    fn added_len(&self) -> usize {
        self.added_len
    }

    fn similarity_percent(&self) -> u8 {
        let span = self.removed_len().max(self.added_len());
        (self.matched * 100 / span.max(1)).min(100) as u8
    }
}

/// Join exact blocks that continue each other on both sides across a short
/// edit, so a moved function with one rewritten line is a single move.
fn merge_nearby_blocks(
    mut exact_blocks: Vec<Vec<(LineId, LineId)>>,
    ordinals: &HashMap<LineId, usize>,
    context_positions: &HashMap<usize, Vec<usize>>,
) -> Vec<MovedSpan> {
    exact_blocks.sort_by_key(|block| {
        let (r, a) = block[0];
        (r.file_index, a.file_index, r.diff_idx, a.diff_idx)
    });
    let ordinal = |id: &LineId| ordinals.get(id).copied().unwrap_or(0);
    let mut spans: Vec<MovedSpan> = Vec::new();
    for block in exact_blocks {
        let (first, last) = (block[0], block[block.len() - 1]);
        if let Some(span) = spans.last_mut() {
            let (prev_r, prev_a) = span.last;
            let has_context_between = |prev: LineId, next: LineId| {
                context_positions
                    .get(&prev.file_index)
                    .is_some_and(|positions| {
                        let start = positions.partition_point(|&p| p <= prev.diff_idx);
                        positions.get(start).is_some_and(|&p| p < next.diff_idx)
                    })
            };
            let gap = |prev: LineId, next: LineId| {
                (prev.file_index == next.file_index
                    && ordinal(&next) > ordinal(&prev)
                    && !has_context_between(prev, next))
                .then(|| ordinal(&next) - ordinal(&prev) - 1)
                .filter(|gap| *gap <= MAX_EDIT_GAP_IN_MOVE)
            };
            if let (Some(removed_gap), Some(added_gap)) =
                (gap(prev_r, first.0), gap(prev_a, first.1))
            {
                span.last = last;
                span.matched += block.len();
                span.removed_len += removed_gap + block.len();
                span.added_len += added_gap + block.len();
                continue;
            }
        }
        spans.push(MovedSpan {
            first,
            last,
            matched: block.len(),
            removed_len: block.len(),
            added_len: block.len(),
        });
    }
    spans
}

fn flush_pending_removed(
    buf: &mut Vec<(LineId, u64)>,
    removed_by_hash: &mut HashMap<u64, Vec<LineId>>,
    hash_map: &mut HashMap<LineId, u64>,
    removed_next: &mut HashMap<LineId, LineId>,
) {
    let mut prev: Option<LineId> = None;
    for (id, h) in buf.drain(..) {
        removed_by_hash.entry(h).or_default().push(id);
        hash_map.insert(id, h);
        if let Some(prev_id) = prev {
            removed_next.insert(prev_id, id);
        }
        prev = Some(id);
    }
}

fn flush_pending_added(
    buf: &mut Vec<(LineId, u64)>,
    added_by_hash: &mut HashMap<u64, Vec<LineId>>,
    hash_map: &mut HashMap<LineId, u64>,
    added_next: &mut HashMap<LineId, LineId>,
) {
    let mut prev: Option<LineId> = None;
    for (id, h) in buf.drain(..) {
        added_by_hash.entry(h).or_default().push(id);
        hash_map.insert(id, h);
        if let Some(prev_id) = prev {
            added_next.insert(prev_id, id);
        }
        prev = Some(id);
    }
}

// Normalized lines have no boundary whitespace, so inserted newlines stay
// separate tokens when each line is tokenized independently.
fn tokenize_normalized_lines<'a>(lines: &'a [Cow<'_, str>]) -> Vec<&'a str> {
    let mut tokens = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            tokens.push("\n");
        }
        tokenize_for_diff_into(line, &mut tokens);
    }
    tokens
}

fn block_similarity(removed: &[Cow<'_, str>], added: &[Cow<'_, str>]) -> f64 {
    if removed.is_empty() || added.is_empty() {
        return 0.0;
    }

    let old_tokens = tokenize_normalized_lines(removed);
    let new_tokens = tokenize_normalized_lines(added);

    TextDiffConfig::default()
        .algorithm(Algorithm::Patience)
        .diff_slices(&old_tokens, &new_tokens)
        .ratio()
        .into()
}

#[allow(clippy::too_many_arguments)]
fn extend_block(
    rem_start: LineId,
    add_start: LineId,
    min_block_size: usize,
    removed_next: &HashMap<LineId, LineId>,
    added_next: &HashMap<LineId, LineId>,
    hash_map: &HashMap<LineId, u64>,
    used_removed: &HashSet<LineId>,
    used_added: &HashSet<LineId>,
) -> Vec<(LineId, LineId)> {
    // Fast reject before heap allocation when a multi-line block cannot even match line 2.
    if min_block_size >= 2 {
        let Some(&nr) = removed_next.get(&rem_start) else {
            return Vec::new();
        };
        let Some(&na) = added_next.get(&add_start) else {
            return Vec::new();
        };
        if used_removed.contains(&nr) || used_added.contains(&na) {
            return Vec::new();
        }
        match (hash_map.get(&nr), hash_map.get(&na)) {
            (Some(rh), Some(ah)) if rh == ah => {}
            _ => return Vec::new(),
        }
    }

    let mut block = Vec::with_capacity(min_block_size.max(2));
    block.push((rem_start, add_start));
    let mut r = rem_start;
    let mut a = add_start;

    loop {
        let next_r = removed_next.get(&r);
        let next_a = added_next.get(&a);
        match (next_r, next_a) {
            (Some(&nr), Some(&na)) => {
                if used_removed.contains(&nr) || used_added.contains(&na) {
                    break;
                }
                match (hash_map.get(&nr), hash_map.get(&na)) {
                    (Some(rh), Some(ah)) if rh == ah => {
                        block.push((nr, na));
                        r = nr;
                        a = na;
                    }
                    _ => break,
                }
            }
            _ => break,
        }
    }

    block
}

fn record_span(
    span: &MovedSpan,
    line_numbers: &HashMap<LineId, u64>,
    blocks: &mut HashMap<(usize, usize), MovedBlock>,
) {
    let (rem_start, add_start) = span.first;
    let (rem_end, add_end) = span.last;
    let line = |id: &LineId| line_numbers.get(id).copied().unwrap_or(0);
    let similarity_percent = span.similarity_percent();
    blocks.insert(
        (rem_start.file_index, rem_start.diff_idx),
        MovedBlock {
            partner_file_index: add_start.file_index,
            partner_start_line: line(&add_start),
            partner_end_line: line(&add_end),
            line_count: span.removed_len(),
            similarity_percent,
        },
    );
    blocks.insert(
        (add_start.file_index, add_start.diff_idx),
        MovedBlock {
            partner_file_index: rem_start.file_index,
            partner_start_line: line(&rem_start),
            partner_end_line: line(&rem_end),
            line_count: span.added_len(),
            similarity_percent,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::tokenize::tokenize_for_diff;
    use crate::types::DiffFile;

    fn make_file(path: &str, patch: &str) -> DiffFile {
        DiffFile::from_patch(path, patch, "modified")
    }

    #[test]
    fn detects_cross_file_move_after_unrelated_changes() {
        let files = [
            make_file(
                "noise.rs",
                "@@ -1,3 +1,3 @@\n-removed alpha\n-removed beta\n-removed gamma\n+added delta\n+added epsilon\n+added zeta\n",
            ),
            make_file(
                "source.rs",
                "@@ -1,3 +1,0 @@\n-let first = item.first;\n-let second = item.second;\n-let third = item.third;\n",
            ),
            make_file(
                "destination.rs",
                "@@ -1,0 +1,3 @@\n+let first = item.first;\n+let second = item.second;\n+let third = item.third;\n",
            ),
        ];
        let map = detect_moved_code(&files, 3);
        for whitespace in [false, true] {
            let map = map.for_whitespace_mode(whitespace);
            assert_eq!(map.moved.len(), 6);
            assert!(map.pairs.iter().all(|((file, _), pair)| {
                (*file == 1 && pair.partner_file_index == 2)
                    || (*file == 2 && pair.partner_file_index == 1)
            }));
        }
    }

    fn moved_function(edited: &[(usize, &str)]) -> [DiffFile; 2] {
        let mut lines: Vec<String> = (0..9)
            .map(|i| format!("    let step_{i} = run_step({i});"))
            .collect();
        let original = lines.clone();
        for (index, text) in edited {
            lines[*index] = text.to_string();
        }
        let removed: String = original.iter().map(|line| format!("-{line}\n")).collect();
        let added: String = lines.iter().map(|line| format!("+{line}\n")).collect();
        [
            make_file("source.rs", &format!("@@ -1,9 +1,0 @@\n{removed}")),
            make_file("destination.rs", &format!("@@ -1,0 +1,9 @@\n{added}")),
        ]
    }

    #[test]
    fn move_with_a_small_edit_is_one_block_with_its_similarity() {
        let files = moved_function(&[(4, "    let step_4 = run_step_checked(4)?;")]);
        let map = detect_moved_code(&files, 3);

        for file_index in [0, 1] {
            let blocks = map.blocks_in_file(file_index);
            assert_eq!(blocks.len(), 1, "file {file_index}: {blocks:?}");
            assert_eq!(blocks[0].line_count, 9);
            assert_eq!(blocks[0].similarity_percent, 88);
            assert_eq!(
                (blocks[0].partner_start_line, blocks[0].partner_end_line),
                (1, 9)
            );
            assert_eq!(
                map.moved_line_count(file_index),
                8,
                "the edited line stays a change"
            );
        }
    }

    #[test]
    fn short_lines_inside_an_exact_move_do_not_lower_its_similarity() {
        let body = "-fn first_step() {\n-    let value = compute();\n-}\n-fn second_step() {\n-    let other = compute();\n-}\n";
        let files = [
            make_file("source.rs", &format!("@@ -1,6 +1,0 @@\n{body}")),
            make_file(
                "destination.rs",
                &format!("@@ -1,0 +1,6 @@\n{}", body.replace('-', "+")),
            ),
        ];
        let map = detect_moved_code(&files, 3);

        let blocks = map.blocks_in_file(1);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].similarity_percent, 100);
        assert_eq!(blocks[0].line_count, 4);
    }

    #[test]
    fn moves_separated_by_unchanged_code_stay_separate_blocks() {
        let first = "let alpha = item.alpha;\nlet beta = item.beta;\nlet gamma = item.gamma;";
        let second = "let delta = item.delta;\nlet epsilon = item.epsilon;\nlet zeta = item.zeta;";
        let side = |sign: char| {
            let lines = |block: &str| -> String {
                block
                    .lines()
                    .map(|line| format!("{sign}{line}\n"))
                    .collect()
            };
            format!("{} unchanged_anchor();\n{}", lines(first), lines(second))
        };
        let files = [
            make_file("source.rs", &format!("@@ -1,7 +1,1 @@\n{}", side('-'))),
            make_file("destination.rs", &format!("@@ -1,1 +1,7 @@\n{}", side('+'))),
        ];
        assert!(!files[0].truncated && !files[1].truncated);
        let map = detect_moved_code(&files, 3);

        for file_index in [0, 1] {
            let blocks = map.blocks_in_file(file_index);
            assert_eq!(blocks.len(), 2, "file {file_index}: {blocks:?}");
            assert!(blocks.iter().all(|block| block.line_count == 3));
        }
    }

    #[test]
    fn moved_blocks_split_by_a_long_edit_stay_separate() {
        let files = moved_function(&[
            (3, "    audit();"),
            (4, "    let step_4 = run_step_checked(4)?;"),
            (5, "    log_step();"),
        ]);
        let map = detect_moved_code(&files, 3);

        assert_eq!(map.blocks_in_file(1).len(), 2);
        assert!(
            map.blocks_in_file(1)
                .iter()
                .all(|block| block.similarity_percent == 100)
        );
    }

    #[test]
    fn per_file_accessors_count_moved_lines_and_list_blocks() {
        let files = [
            make_file(
                "source.rs",
                "@@ -1,3 +1,0 @@\n-let first = item.first;\n-let second = item.second;\n-let third = item.third;\n",
            ),
            make_file(
                "destination.rs",
                "@@ -1,0 +1,3 @@\n+let first = item.first;\n+let second = item.second;\n+let third = item.third;\n",
            ),
            make_file("other.rs", "@@ -1,1 +1,1 @@\n-a\n+b\n"),
        ];
        let map = detect_moved_code(&files, 3);

        assert!(!map.is_empty());
        assert_eq!(map.moved_line_count(0), 3);
        assert_eq!(map.moved_line_count(2), 0);
        let blocks = map.blocks_in_file(1);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].partner_file_index, 0);
        assert_eq!(blocks[0].line_count, 3);
        assert!(map.blocks_in_file(2).is_empty());
        assert!(MovedCodeMap::empty().is_empty());
    }

    #[test]
    fn detects_moves_matching_only_after_unicode_whitespace_normalization() {
        let files = [
            make_file(
                "source.rs",
                "@@ -1,3 +1,0 @@\n-let alpha = π_value;\n-let beta = λ_value;\n-let gamma = δ_value;\n",
            ),
            make_file(
                "destination.rs",
                "@@ -1,0 +1,3 @@\n+  let\u{2003}alpha   = π_value;\n+let\tbeta = λ_value;\n+let  gamma = δ_value;\n",
            ),
        ];
        let map = detect_moved_code(&files, 3);
        for whitespace in [false, true] {
            let map = map.for_whitespace_mode(whitespace);
            assert_eq!(map.moved.len(), 6);
            assert!(map.blocks.values().all(|block| block.line_count == 3));
        }
    }

    #[test]
    fn matching_destination_does_not_turn_modified_source_into_move() {
        let files = [
            make_file(
                "source.rs",
                "@@ -1,3 +1,3 @@\n-let first = customer.first;\n-let second = customer.second;\n-let third = customer.third;\n+let first = person.first;\n+let second = person.second;\n+let third = person.third;\n",
            ),
            make_file(
                "destination.rs",
                "@@ -1,0 +1,3 @@\n+let first = customer.first;\n+let second = customer.second;\n+let third = customer.third;\n",
            ),
        ];
        let map = detect_moved_code(&files, 3);
        assert!(map.for_whitespace_mode(false).moved.is_empty());
        assert!(map.for_whitespace_mode(true).moved.is_empty());
    }

    #[test]
    fn whitespace_filtering_can_split_a_modified_region_into_move_source() {
        let mut patch = String::from("@@ -1,8 +1,6 @@\n");
        for index in 0..5 {
            patch.push_str(&format!("-let white_{index} = stable.value_{index};\n+  let white_{index} = stable.value_{index};\n"));
        }
        patch.push_str("-send_alpha_customer_event();\n-send_beta_customer_event();\n-send_gamma_customer_event();\n+invoke_extracted_helper();\n");
        let files = [
            make_file("source.rs", &patch),
            make_file(
                "destination.rs",
                "@@ -1,0 +1,3 @@\n+send_alpha_customer_event();\n+send_beta_customer_event();\n+send_gamma_customer_event();\n",
            ),
        ];
        let map = detect_moved_code(&files, 3);
        assert!(map.for_whitespace_mode(false).moved.is_empty());
        assert_eq!(map.for_whitespace_mode(true).moved.len(), 6);
    }

    #[test]
    fn repeated_modified_regions_remain_excluded_as_move_sources() {
        let region = "-let first = customer.first;\n-let second = customer.second;\n-let third = customer.third;\n+let first = person.first;\n+let second = person.second;\n+let third = person.third;\n";
        let patch = format!("@@ -1,3 +1,3 @@\n{region}@@ -20,3 +20,3 @@\n{region}");
        let files = [
            make_file("source.rs", &patch),
            make_file(
                "destination.rs",
                "@@ -1,0 +1,3 @@\n+let first = customer.first;\n+let second = customer.second;\n+let third = customer.third;\n",
            ),
        ];
        let map = detect_moved_code(&files, 3);
        assert!(map.for_whitespace_mode(false).moved.is_empty());
        assert!(map.for_whitespace_mode(true).moved.is_empty());
    }

    #[test]
    fn identical_removed_lines_with_different_replacements_have_separate_classification() {
        let removed = "-let first = customer.first;\n-let second = customer.second;\n-let third = customer.third;\n";
        let modified = format!(
            "@@ -1,3 +1,3 @@\n{removed}+let first = person.first;\n+let second = person.second;\n+let third = person.third;\n"
        );
        let extracted = format!("@@ -1,3 +1,1 @@\n{removed}+invoke_extracted_helper();\n");
        let files = [
            make_file("modified.rs", &modified),
            make_file("extracted.rs", &extracted),
            make_file(
                "destination.rs",
                "@@ -1,0 +1,3 @@\n+let first = customer.first;\n+let second = customer.second;\n+let third = customer.third;\n",
            ),
        ];
        let map = detect_moved_code(&files, 3);
        for whitespace in [false, true] {
            let variant = map.for_whitespace_mode(whitespace);
            assert_eq!(variant.moved.len(), 6);
            assert!(variant.pairs.iter().all(|((file, _), pair)| {
                (*file == 1 && pair.partner_file_index == 2)
                    || (*file == 2 && pair.partner_file_index == 1)
            }));
        }
    }

    #[test]
    fn normalization_preserves_tokens_and_collapses_unicode_whitespace() {
        let cases = [
            ("", ""),
            (" \t\r\n\u{a0}\u{2003}\u{3000}", ""),
            ("  alpha\t\t beta\r\n gamma  ", "alpha beta gamma"),
            (
                "\u{a0}π_value\u{2003}λ_value\u{3000}δ_value\u{a0}",
                "π_value λ_value δ_value",
            ),
            ("\u{200b}alpha\u{feff} beta", "\u{200b}alpha\u{feff} beta"),
        ];
        for (input, expected) in cases {
            assert_eq!(normalize(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn normalization_borrows_when_no_copy_is_needed() {
        for input in ["", "alpha_identifier", "変数_π", "\u{200b}value\u{feff}"] {
            assert!(matches!(normalize(input), Cow::Borrowed(value) if value == input));
        }
        assert!(matches!(normalize(" \t\r\n\u{a0}"), Cow::Borrowed("")));
        for input in [" alpha ", "alpha\t beta", "\u{a0}π\u{2003}λ"] {
            assert!(matches!(normalize(input), Cow::Owned(_)));
        }
    }

    #[test]
    fn normalized_line_tokens_match_joined_tokens() {
        let cases: &[&[&str]] = &[
            &["alpha_identifier", "beta_identifier", "gamma_identifier"],
            &["   let value = 10;  ", "\treturn other_value;"],
            &["変数_名 = π_value;", "notify!(\"用户\");"],
            &["alpha\r\nbeta", "\u{a0}gamma\u{2003}delta\u{3000}"],
            &["", " \t", "}", "valid_identifier"],
        ];
        for raw in cases {
            let lines: Vec<_> = raw
                .iter()
                .map(|s| normalize(s))
                .filter(|s| s.len() >= MIN_LINE_LEN_FOR_MOVE)
                .collect();
            let joined = lines.join("\n");
            assert_eq!(
                tokenize_normalized_lines(&lines),
                tokenize_for_diff(&joined)
            );
        }
    }

    #[test]
    fn normalized_line_similarity_matches_joined_patience_ratio() {
        let cases: &[(&[&str], &[&str])] = &[
            (
                &["let alpha = 10;", "return alpha;"],
                &["let beta = 20;", "return beta;", "notify_user();"],
            ),
            (
                &["変数 = π_value;", "alpha_identifier"],
                &["変数 = λ_value;", "beta_identifier"],
            ),
            (
                &["alpha_identifier", "beta_identifier"],
                &["beta_identifier", "alpha_identifier"],
            ),
            (&[" \t", "}"], &["notify_user();"]),
        ];
        for (removed, added) in cases {
            let removed: Vec<_> = removed
                .iter()
                .map(|s| normalize(s))
                .filter(|s| s.len() >= MIN_LINE_LEN_FOR_MOVE)
                .collect();
            let added: Vec<_> = added
                .iter()
                .map(|s| normalize(s))
                .filter(|s| s.len() >= MIN_LINE_LEN_FOR_MOVE)
                .collect();
            let expected: f64 = if removed.is_empty() || added.is_empty() {
                0.0
            } else {
                let old = removed.join("\n");
                let new = added.join("\n");
                TextDiffConfig::default()
                    .algorithm(Algorithm::Patience)
                    .diff_slices(&tokenize_for_diff(&old), &tokenize_for_diff(&new))
                    .ratio()
                    .into()
            };
            assert_eq!(block_similarity(&removed, &added), expected);
        }
    }

    #[test]
    fn detects_moved_block_across_files() {
        let file_a = make_file(
            "a.rs",
            "@@ -1,5 +1,2 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
        );
        let file_b = make_file(
            "b.rs",
            "@@ -1,2 +1,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
        );
        let map = detect_moved_code(&[file_a, file_b], 3);

        // 4 removed + 4 added = 8 moved entries
        assert!(
            map.moved.len() >= 6,
            "expected at least 6 moved entries, got {}",
            map.moved.len()
        );
    }

    #[test]
    fn moves_in_separate_hunks_keep_distinct_partners_and_line_numbers() {
        let files = [
            make_file(
                "source.rs",
                "@@ -1,3 +1,0 @@\n-alpha_first();\n-alpha_second();\n-alpha_third();\n@@ -20,3 +17,0 @@\n-beta_first();\n-beta_second();\n-beta_third();\n",
            ),
            make_file(
                "alpha.rs",
                "@@ -0,0 +1,3 @@\n+alpha_first();\n+alpha_second();\n+alpha_third();\n",
            ),
            make_file(
                "beta.rs",
                "@@ -0,0 +1,3 @@\n+beta_first();\n+beta_second();\n+beta_third();\n",
            ),
        ];
        let map = detect_moved_code(&files, 3);
        for whitespace in [false, true] {
            let variant = map.for_whitespace_mode(whitespace);
            assert_eq!(variant.moved.len(), 12);
            for (source_idx, destination, source_line) in [(1, 1, 1), (5, 2, 20)] {
                let forward = variant.partner(0, source_idx).unwrap();
                assert_eq!(forward.partner_file_index, destination);
                assert_eq!(forward.partner_line, 1);
                let reverse = variant.partner(destination, 1).unwrap();
                assert_eq!(reverse.partner_file_index, 0);
                assert_eq!(reverse.partner_diff_idx, source_idx);
                assert_eq!(reverse.partner_line, source_line);
                assert_eq!(variant.block(destination, 1).unwrap().line_count, 3);
            }
        }
    }

    #[test]
    fn ignores_short_blocks() {
        let file_a = make_file("a.rs", "@@ -1,2 +1,1 @@\n-line one\n-line two\n context\n");
        let file_b = make_file("b.rs", "@@ -1,1 +1,2 @@\n context\n+line one\n+line two\n");
        let map = detect_moved_code(&[file_a, file_b], 3);

        // Only 2 lines, below min_block_size of 3
        assert!(map.moved.is_empty(), "expected no moves for 2-line block");
    }

    #[test]
    fn ignores_trivial_lines() {
        // Lines shorter than 4 chars normalized should be skipped
        let file_a = make_file("a.rs", "@@ -1,3 +1,1 @@\n-}\n-}\n-}\n context\n");
        let file_b = make_file("b.rs", "@@ -1,1 +1,3 @@\n context\n+}\n+}\n+}\n");
        let map = detect_moved_code(&[file_a, file_b], 3);

        assert!(
            map.moved.is_empty(),
            "trivial lines should not be detected as moved"
        );
    }

    #[test]
    fn detects_moved_within_same_file() {
        let file = make_file(
            "a.rs",
            "@@ -1,6 +1,6 @@\n-fn foo() {\n-    do_something();\n-    do_another_thing();\n-}\n context between\n context between2\n+fn foo() {\n+    do_something();\n+    do_another_thing();\n+}\n",
        );
        let map = detect_moved_code(&[file], 3);
        assert!(
            map.moved.len() >= 6,
            "expected moved detection within same file, got {}",
            map.moved.len()
        );
    }

    #[test]
    fn handles_whitespace_differences() {
        let file_a = make_file(
            "a.rs",
            "@@ -1,3 +1,0 @@\n-    fn hello() {\n-        println!(\"hi\");\n-        return true;\n",
        );
        let file_b = make_file(
            "b.rs",
            "@@ -0,0 +1,3 @@\n+fn hello() {\n+    println!(\"hi\");\n+    return true;\n",
        );
        let map = detect_moved_code(&[file_a, file_b], 3);
        assert!(
            map.moved.len() >= 6,
            "whitespace-different moves should be detected, got {}",
            map.moved.len()
        );
    }

    #[test]
    fn ignores_modified_lines_as_move_source() {
        // File A: lines are MODIFIED (removed then replaced with different content).
        // File B: adds lines with the same content as the OLD version in file A.
        // The removed lines in file A are modifications, not deletions,
        // so they should NOT be matched as move sources.
        let file_a = make_file(
            "a.go",
            "@@ -1,5 +1,5 @@\n context\n-    Geojson:      []byte(`{}`),\n-    IsActive:     true,\n-    DataVersion:  1,\n+    Geojson:      geojson,\n+    IsActive:     isActive,\n+    DataVersion:  version,\n context\n",
        );
        let file_b = make_file(
            "b.go",
            "@@ -1,1 +1,5 @@\n context\n+    Geojson:      []byte(`{}`),\n+    IsActive:     true,\n+    DataVersion:  1,\n",
        );
        let map = detect_moved_code(&[file_a, file_b], 3);
        assert!(
            map.moved.is_empty(),
            "modified (replaced) lines should not be detected as move source, got {}",
            map.moved.len()
        );
    }

    #[test]
    fn still_detects_pure_deletion_as_move_source() {
        // File A: lines are purely DELETED (no replacement follows).
        // File B: adds the same lines.
        // This IS a real move.
        let file_a = make_file(
            "a.go",
            "@@ -1,5 +1,1 @@\n context\n-    Geojson:      []byte(`{}`),\n-    IsActive:     true,\n-    DataVersion:  1,\n",
        );
        let file_b = make_file(
            "b.go",
            "@@ -1,1 +1,5 @@\n context\n+    Geojson:      []byte(`{}`),\n+    IsActive:     true,\n+    DataVersion:  1,\n",
        );
        let map = detect_moved_code(&[file_a, file_b], 3);
        assert!(
            map.moved.len() >= 6,
            "pure deletions matched with additions should be detected as moved, got {}",
            map.moved.len()
        );
    }

    #[test]
    fn partner_info_populated_for_cross_file_move() {
        let file_a = make_file(
            "a.rs",
            "@@ -1,5 +1,2 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
        );
        let file_b = make_file(
            "b.rs",
            "@@ -1,2 +1,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
        );
        let map = detect_moved_code(&[file_a, file_b], 3);
        // Check that partner info exists for moved lines
        let has_partners = map.pairs.values().any(|p| p.partner_line > 0);
        assert!(
            has_partners,
            "moved lines should have partner info with line numbers"
        );
        // Cross-file: removed in file 0 should point to file 1
        let rem_partner = map
            .pairs
            .iter()
            .find(|((fi, _), p)| *fi == 0 && p.partner_file_index == 1);
        assert!(
            rem_partner.is_some(),
            "removed lines in file 0 should point to file 1"
        );
    }

    #[test]
    fn ignores_displaced_lines_in_same_hunk() {
        // Lines removed then re-added with new lines inserted between them
        // (no context line separation) should NOT be detected as moved.
        let file = make_file(
            "a.go",
            "@@ -1,7 +1,10 @@\n \n-\"err_web\": {Type, State, false},\n-\"err_api\": {Type, State, false},\n-\"err_cli\": {Type, State, false},\n+\"ok_ready\": {Type, State, true},\n+\"ok_running\": {Type, State, true},\n+\"ok_pending\": {Type, State, true},\n+\"err_web\": {Type, State, false},\n+\"err_api\": {Type, State, false},\n+\"err_cli\": {Type, State, false},\n \n \n",
        );
        let map = detect_moved_code(&[file], 3);
        assert!(
            map.moved.is_empty(),
            "displaced lines (no context between) should not be detected as moved, got {}",
            map.moved.len()
        );
    }

    #[test]
    fn related_representatives_groups_cross_file_moves() {
        let file_a = make_file(
            "a.rs",
            "@@ -1,5 +1,2 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
        );
        let file_b = make_file(
            "b.rs",
            "@@ -1,2 +1,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
        );
        let file_c = make_file("c.rs", "@@ -1,1 +1,2 @@\n context\n+unrelated addition\n");
        let map = detect_moved_code(&[file_a, file_b, file_c], 3);
        let reps = map.related_representatives(3);

        assert_eq!(reps[0], reps[1], "a.rs and b.rs should share a component");
        assert_ne!(reps[0], reps[2], "c.rs should stay isolated");
    }

    #[test]
    fn related_representatives_ignores_same_file_moves() {
        let file = make_file(
            "a.rs",
            "@@ -1,6 +1,6 @@\n-fn foo() {\n-    do_something();\n-    do_another_thing();\n-}\n context between\n context between2\n+fn foo() {\n+    do_something();\n+    do_another_thing();\n+}\n",
        );
        let map = detect_moved_code(&[file], 3);
        assert!(!map.moved.is_empty());
        let reps = map.related_representatives(1);
        assert_eq!(reps, vec![0]);
    }

    #[test]
    fn detects_extracted_block_as_moved_when_source_replacement_is_dissimilar() {
        let file = make_file(
            "item_list.ts",
            "@@ -70,6 +70,16 @@\n+export const formatItemListRow = (item: Item): ItemListRow => ({\n+  accountId: item.accountId,\n+  catalogItemId: item.catalogItemId,\n+  name: item.name,\n+  code: item.code,\n+  category: ItemCategoryLabels[item.category],\n+  note: item.note,\n+  internalNote: item.internalNote,\n+  isPrimary: item.isPrimary,\n+});\n+\n export const useItemList = () => {\n   const items = useMemo(() => {\n-    return (query.searchCatalogItems || []).map((item) => ({\n-      accountId: item.accountId,\n-      catalogItemId: item.catalogItemId,\n-      name: item.name,\n-      code: item.code,\n-      category: ItemCategoryLabels[item.category],\n-      note: item.note,\n-      internalNote: item.internalNote,\n-      isPrimary: item.isPrimary,\n-    }));\n+    return (query.searchCatalogItems || []).map(formatItemListRow);\n   });\n }\n",
        );

        let map = detect_moved_code(&[file], 3);
        assert!(
            map.moved.len() >= 6,
            "expected extracted body lines to be treated as moved, got {}",
            map.moved.len()
        );
        assert!(
            map.pairs.values().any(|pair| pair.partner_file_index == 0),
            "expected same-file partner info for extracted block"
        );
        assert!(
            map.blocks
                .values()
                .any(|block| block.partner_file_index == 0 && block.line_count >= 3),
            "expected moved block metadata for extracted block"
        );
    }

    use std::collections::BTreeSet;

    /// With ignore-whitespace on, annotation renders filtered hunks, so the
    /// marks have to be indexed against those.
    #[test]
    fn whitespace_filtered_variant_indexes_the_rendered_lines() {
        let donor = DiffFile::from_patch(
            "a.rs",
            "@@ -1,5 +1,1 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
            "modified",
        );
        let receiver = DiffFile::from_patch(
            "b.rs",
            "@@ -1,2 +1,2 @@\n-  let value = 1;\n+    let value = 1;\n@@ -10,1 +10,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
            "modified",
        );
        let files = vec![donor, receiver];
        let map = detect_moved_code(&files, 3);

        let raw = map.for_whitespace_mode(false);
        let filtered = map.for_whitespace_mode(true);

        // The indent-only hunk is dropped by filtering, so the marks in b.rs
        // must sit at different diff_idx values in the two variants.
        let raw_marks: BTreeSet<usize> = raw
            .moved
            .iter()
            .filter(|(file, _)| *file == 1)
            .map(|(_, idx)| *idx)
            .collect();
        let filtered_marks: BTreeSet<usize> = filtered
            .moved
            .iter()
            .filter(|(file, _)| *file == 1)
            .map(|(_, idx)| *idx)
            .collect();

        assert_eq!(raw_marks.len(), filtered_marks.len());
        assert!(!raw_marks.is_empty());
        assert_ne!(raw_marks, filtered_marks);
    }

    /// Nothing to filter means one map serves both modes.
    #[test]
    fn no_whitespace_only_change_means_no_second_variant() {
        let donor = DiffFile::from_patch(
            "a.rs",
            "@@ -1,5 +1,1 @@\n-fn hello() {\n-    println!(\"hello\");\n-    println!(\"world\");\n-}\n context line\n",
            "modified",
        );
        let receiver = DiffFile::from_patch(
            "b.rs",
            "@@ -1,2 +1,5 @@\n context line\n+fn hello() {\n+    println!(\"hello\");\n+    println!(\"world\");\n+}\n",
            "modified",
        );
        let map = detect_moved_code(&[donor, receiver], 3);

        assert!(map.whitespace_filtered.is_none());
        assert!(std::ptr::eq(map.for_whitespace_mode(true), &map));
    }
    #[test]
    fn file_clone_preserves_selected_variant_and_cross_file_partners() {
        let mut map = MovedCodeMap::empty();
        for file in 0..3 {
            map.moved.insert((file, 2));
            map.pairs.insert(
                (file, 2),
                MovedPair {
                    partner_file_index: (file + 1) % 3,
                    partner_line: 12,
                    partner_diff_idx: 7,
                },
            );
            map.blocks.insert(
                (file, 2),
                MovedBlock {
                    partner_file_index: (file + 1) % 3,
                    partner_start_line: 12,
                    partner_end_line: 15,
                    line_count: 4,
                    similarity_percent: 100,
                },
            );
        }
        let mut filtered = map.clone();
        filtered.moved.insert((1, 9));
        map.whitespace_filtered = Some(Box::new(filtered));
        for ignore_whitespace in [false, true] {
            let source = map.for_whitespace_mode(ignore_whitespace);
            for target in [0, 1, 99] {
                let scoped = map.clone_for_file(target, ignore_whitespace);
                assert!(scoped.whitespace_filtered.is_none());
                assert_eq!(
                    scoped.moved.len(),
                    source
                        .moved
                        .iter()
                        .filter(|(file, _)| *file == target)
                        .count()
                );
                assert_eq!(
                    scoped.pairs.len(),
                    source
                        .pairs
                        .keys()
                        .filter(|(file, _)| *file == target)
                        .count()
                );
                assert_eq!(
                    scoped.blocks.len(),
                    source
                        .blocks
                        .keys()
                        .filter(|(file, _)| *file == target)
                        .count()
                );
                for file in 0..3 {
                    for idx in [2, 9] {
                        assert_eq!(
                            scoped.is_moved(file, idx),
                            file == target && source.is_moved(file, idx)
                        );
                        let pair = if file == target {
                            source.partner(file, idx)
                        } else {
                            None
                        };
                        let block = if file == target {
                            source.block(file, idx)
                        } else {
                            None
                        };
                        assert_eq!(
                            format!("{:?}", scoped.partner(file, idx)),
                            format!("{pair:?}")
                        );
                        assert_eq!(
                            format!("{:?}", scoped.block(file, idx)),
                            format!("{block:?}")
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn file_clone_fast_path_checks_all_maps_and_keeps_only_selected_variant() {
        let mut map = MovedCodeMap::empty();
        map.moved.insert((0, 2));
        map.pairs.insert(
            (0, 2),
            MovedPair {
                partner_file_index: 9,
                partner_line: 10,
                partner_diff_idx: 3,
            },
        );
        let mut filtered = MovedCodeMap::empty();
        filtered.moved.insert((0, 7));
        map.whitespace_filtered = Some(Box::new(filtered));
        let raw = map.clone_for_file(0, false);
        assert_eq!(raw.moved, HashSet::from([(0, 2)]));
        assert!(raw.whitespace_filtered.is_none());
        assert_eq!(raw.partner(0, 2).unwrap().partner_file_index, 9);
        let filtered = map.clone_for_file(0, true);
        assert_eq!(filtered.moved, HashSet::from([(0, 7)]));
        assert!(filtered.whitespace_filtered.is_none());
        map.pairs.insert(
            (1, 3),
            MovedPair {
                partner_file_index: 0,
                partner_line: 10,
                partner_diff_idx: 2,
            },
        );
        map.blocks.insert(
            (2, 4),
            MovedBlock {
                partner_file_index: 0,
                partner_start_line: 10,
                partner_end_line: 12,
                line_count: 3,
                similarity_percent: 100,
            },
        );
        let scoped = map.clone_for_file(0, false);
        assert!(scoped.partner(1, 3).is_none());
        assert!(scoped.block(2, 4).is_none());
        map.moved.clear();
        let scoped = map.clone_for_file(0, false);
        assert!(scoped.partner(1, 3).is_none());
        assert!(scoped.block(2, 4).is_none());
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        fn body_line_strategy() -> impl Strategy<Value = String> {
            prop_oneof![
                Just("let alpha_value = compute_result(input_a);".to_string()),
                Just("let beta_value = transform_item(alpha_value);".to_string()),
                Just("let gamma_value = finalize_output(beta_value);".to_string()),
                Just("    let alpha_value = compute_result(input_a);".to_string()),
                Just("return validate_response(gamma_value);".to_string()),
                Just("short".to_string()),
            ]
        }

        fn patch_from_lines(lines: &[(u8, String)]) -> String {
            let mut out = String::from("@@ -1,1 +1,1 @@\n");
            for (kind, text) in lines {
                let prefix = match kind % 3 {
                    0 => '-',
                    1 => '+',
                    _ => ' ',
                };
                out.push(prefix);
                out.push_str(text);
                out.push('\n');
            }
            out
        }

        proptest! {
            #[test]
            fn detect_moved_code_pairs_are_symmetric_and_in_bounds(
                file0 in prop::collection::vec((0u8..3, body_line_strategy()), 1..14),
                file1 in prop::collection::vec((0u8..3, body_line_strategy()), 1..14),
                min_block in 1usize..=4,
            ) {
                let files = vec![
                    DiffFile::from_patch("a.rs", &patch_from_lines(&file0), "modified"),
                    DiffFile::from_patch("b.rs", &patch_from_lines(&file1), "modified"),
                ];
                let map = detect_moved_code(&files, min_block);

                for ignore_ws in [false, true] {
                    let active = map.for_whitespace_mode(ignore_ws);
                    let hunks_per_file: Vec<Vec<DiffHunk>> = files
                        .iter()
                        .map(|f| {
                            if ignore_ws {
                                crate::types::filter_whitespace_hunks(&f.hunks)
                            } else {
                                f.hunks.clone()
                            }
                        })
                        .collect();
                    let walk_lens: Vec<usize> = hunks_per_file
                        .iter()
                        .map(|h| walk_diff(h).count())
                        .collect();

                    for &(file_idx, diff_idx) in &active.moved {
                        prop_assert!(file_idx < files.len());
                        prop_assert!(diff_idx < walk_lens[file_idx]);
                        let partner = active.partner(file_idx, diff_idx);
                        prop_assert!(partner.is_some());
                        let p = partner.unwrap();
                        prop_assert!(p.partner_file_index < files.len());
                        prop_assert!(p.partner_diff_idx < walk_lens[p.partner_file_index]);
                        prop_assert!(active.is_moved(p.partner_file_index, p.partner_diff_idx));
                        let back = active.partner(p.partner_file_index, p.partner_diff_idx);
                        prop_assert!(back.is_some());
                        let back = back.unwrap();
                        prop_assert_eq!(back.partner_file_index, file_idx);
                        prop_assert_eq!(back.partner_diff_idx, diff_idx);
                    }

                    for &(f, idx) in active.pairs.keys() {
                        prop_assert!(active.is_moved(f, idx));
                    }
                }
            }
        }
    }
}
