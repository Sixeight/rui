use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

pub(crate) struct LruCache<K: Eq + Hash + Clone, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    capacity: usize,
}

impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        if self.map.contains_key(key) {
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.clone());
            self.map.get(key)
        } else {
            None
        }
    }

    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<K> {
        let mut evicted = None;
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        } else if self.order.len() >= self.capacity
            && let Some(old) = self.order.pop_front()
        {
            self.map.remove(&old);
            evicted = Some(old);
        }
        self.order.push_back(key.clone());
        self.map.insert(key, value);
        evicted
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.map.remove(key)
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Look up without promoting the entry. For callers that only hold `&self`.
    pub(crate) fn peek(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    /// Promotes, like `get` — an entry being drawn every frame must not be the
    /// first one evicted.
    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if self.map.contains_key(key) {
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.clone());
        }
        self.map.get_mut(key)
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
        self.map.iter_mut()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    pub(crate) fn order(&self) -> &VecDeque<K> {
        &self.order
    }
}

#[cfg(test)]
mod lru_tests {
    use super::LruCache;

    #[test]
    fn insert_past_capacity_evicts_the_least_recently_used() {
        let mut cache: LruCache<&str, usize> = LruCache::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        // Touch "a" so "b" becomes the least recently used.
        assert_eq!(cache.get(&"a"), Some(&1));

        let evicted = cache.insert("c", 3);

        assert_eq!(evicted, Some("b"));
        assert_eq!(cache.len(), 2);
        assert!(cache.contains_key(&"a"));
        assert!(cache.contains_key(&"c"));
    }

    #[test]
    fn peek_does_not_change_the_eviction_order() {
        let mut cache: LruCache<&str, usize> = LruCache::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        assert_eq!(cache.peek(&"a"), Some(&1));

        assert_eq!(cache.insert("c", 3), Some("a"));
    }
}
