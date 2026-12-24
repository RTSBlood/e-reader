//! Least-recently-used cache bounded by a size in bytes.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

/// Memory budgets of the caches, by platform.
pub mod budgets {
    const MIB: usize = 1024 * 1024;
    /// Ready tiles kept by the interface thread.
    pub const TILES: usize = if cfg!(target_os = "android") { 64 } else { 192 } * MIB;
    /// Decoded source images kept by the document thread.
    pub const SOURCES: usize = if cfg!(target_os = "android") { 64 } else { 160 } * MIB;
    /// Typeset text of an EPUB kept by the document thread.
    pub const TYPESET: usize = if cfg!(target_os = "android") { 16 } else { 48 } * MIB;
    /// Decoded covers shown by the library.
    pub const COVERS: usize = 48;
}

/// The two most recently used entries always stay, even over budget, so
/// that a single huge item can still be displayed.
pub struct LruCache<K, V> {
    budget: usize,
    used: usize,
    clock: u64,
    entries: HashMap<K, Entry<V>>,
    order: BTreeMap<u64, K>,
}

struct Entry<V> {
    value: V,
    size: usize,
    stamp: u64,
}

const ALWAYS_KEPT: usize = 2;

impl<K: Hash + Eq + Clone, V> LruCache<K, V> {
    pub fn new(budget: usize) -> Self {
        LruCache {
            budget,
            used: 0,
            clock: 0,
            entries: HashMap::new(),
            order: BTreeMap::new(),
        }
    }

    /// Changes the budget, and evicts at once what does not fit any more.
    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        self.evict();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total size of the entries.
    pub fn used(&self) -> usize {
        self.used
    }

    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Returns the value and marks it as the most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let stamp = self.tick();
        let entry = self.entries.get_mut(key)?;
        self.order.remove(&entry.stamp);
        entry.stamp = stamp;
        self.order.insert(stamp, key.clone());
        Some(&entry.value)
    }

    /// Returns the value without changing the order.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|e| &e.value)
    }

    /// Inserts or replaces a value of `size` bytes, then evicts as needed.
    pub fn insert(&mut self, key: K, value: V, size: usize) {
        self.remove(&key);
        let stamp = self.tick();
        self.order.insert(stamp, key.clone());
        self.entries.insert(key, Entry { value, size, stamp });
        self.used += size;
        self.evict();
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let entry = self.entries.remove(key)?;
        self.order.remove(&entry.stamp);
        self.used -= entry.size;
        Some(entry.value)
    }

    /// Removes every entry for which `keep` returns `false`.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        let doomed: Vec<K> = self
            .entries
            .iter()
            .filter(|(k, e)| !keep(k, &e.value))
            .map(|(k, _)| k.clone())
            .collect();
        for key in doomed {
            self.remove(&key);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.used = 0;
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn evict(&mut self) {
        while self.used > self.budget && self.entries.len() > ALWAYS_KEPT {
            let Some((_, key)) = self.order.pop_first() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&key) {
                self.used -= entry.size;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_budget_and_evicts_least_recent() {
        let mut cache = LruCache::new(100);
        for i in 0..10 {
            cache.insert(i, i, 30);
            assert!(cache.used() <= 100 || cache.len() <= 2);
        }
        assert_eq!(cache.len(), 3);
        assert!(cache.contains(&9) && cache.contains(&8) && cache.contains(&7));
        cache.get(&7);
        cache.insert(10, 10, 30);
        assert!(cache.contains(&7));
        assert!(!cache.contains(&8));
    }

    #[test]
    fn always_keeps_the_two_most_recent() {
        let mut cache = LruCache::new(10);
        cache.insert("a", 1, 100);
        cache.insert("b", 2, 100);
        assert_eq!(cache.len(), 2);
        cache.insert("c", 3, 100);
        assert_eq!(cache.len(), 2);
        assert!(cache.contains(&"b") && cache.contains(&"c"));
        assert_eq!(cache.used(), 200);
    }

    #[test]
    fn replace_and_retain_keep_accounting_right() {
        let mut cache = LruCache::new(1000);
        cache.insert(1, "x", 10);
        cache.insert(1, "y", 20);
        assert_eq!(cache.used(), 20);
        assert_eq!(cache.peek(&1), Some(&"y"));
        cache.insert(2, "z", 5);
        cache.retain(|k, _| *k == 2);
        assert_eq!(cache.used(), 5);
        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.used(), 0);
    }
}
