use std::collections::{HashMap, VecDeque};

#[derive(Clone, PartialEq, Eq, Hash)]
struct RenderCacheKey {
    file_index: usize,
    file_version: usize,
}

type WordDiffMap = HashMap<(u64, u64, bool), Vec<(usize, usize)>>;

pub struct RenderCacheEntry {
    pub syntax: HashMap<(u64, u8), Vec<ratatui::text::Span<'static>>>,
    pub word_diff: WordDiffMap,
}

pub struct RenderCache {
    entries: HashMap<RenderCacheKey, RenderCacheEntry>,
    order: VecDeque<RenderCacheKey>,
    capacity: usize,
    current_key: RenderCacheKey,
}

impl RenderCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            capacity: 8,
            current_key: RenderCacheKey {
                file_index: usize::MAX,
                file_version: usize::MAX,
            },
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub(crate) fn set_current(
        &mut self,
        file_index: usize,
        file_version: usize,
        _comments_version: usize,
    ) {
        self.current_key = RenderCacheKey {
            file_index,
            file_version,
        };
        if !self.entries.contains_key(&self.current_key) {
            if self.order.len() >= self.capacity
                && let Some(old) = self.order.pop_front()
            {
                self.entries.remove(&old);
            }
            self.order.push_back(self.current_key.clone());
            self.entries.insert(
                self.current_key.clone(),
                RenderCacheEntry {
                    syntax: HashMap::new(),
                    word_diff: HashMap::new(),
                },
            );
        } else {
            if let Some(pos) = self.order.iter().position(|k| k == &self.current_key) {
                self.order.remove(pos);
            }
            self.order.push_back(self.current_key.clone());
        }
    }

    pub fn syntax(&self) -> &HashMap<(u64, u8), Vec<ratatui::text::Span<'static>>> {
        static EMPTY: std::sync::OnceLock<HashMap<(u64, u8), Vec<ratatui::text::Span<'static>>>> =
            std::sync::OnceLock::new();
        self.entries
            .get(&self.current_key)
            .map(|e| &e.syntax)
            .unwrap_or_else(|| EMPTY.get_or_init(HashMap::new))
    }

    pub fn syntax_mut(&mut self) -> &mut HashMap<(u64, u8), Vec<ratatui::text::Span<'static>>> {
        &mut self
            .entries
            .get_mut(&self.current_key)
            .expect("set_current must be called first")
            .syntax
    }

    pub fn word_diff(&self) -> &WordDiffMap {
        static EMPTY: std::sync::OnceLock<WordDiffMap> = std::sync::OnceLock::new();
        self.entries
            .get(&self.current_key)
            .map(|e| &e.word_diff)
            .unwrap_or_else(|| EMPTY.get_or_init(HashMap::new))
    }

    pub fn word_diff_mut(&mut self) -> &mut WordDiffMap {
        &mut self
            .entries
            .get_mut(&self.current_key)
            .expect("set_current must be called first")
            .word_diff
    }
}
