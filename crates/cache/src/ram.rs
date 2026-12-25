//! Memory cache that counts bytes, not entries.
use std::{
    collections::{BTreeMap, HashMap},
    hash::Hash,
    sync::{Mutex, MutexGuard, PoisonError},
};
use sumiya_diagnostics::Counter;

struct Entry<V> {
    value: V,
    weight: u64,
    used: u64,
    hit: bool,
}
struct State<K, V> {
    entries: HashMap<K, Entry<V>>,
    /// Keys by the last time they were used.
    order: BTreeMap<u64, K>,
    clock: u64,
    weight: u64,
    budget: u64,
}

/// Safe to share. Values are cloned out, so `V` is usually an `Arc` or a handle.
pub struct RamCache<K, V>(Mutex<State<K, V>>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct RamStats {
    pub entries: usize,
    pub bytes: u64,
    pub budget: u64,
}

impl<K: Eq + Hash + Clone, V: Clone> RamCache<K, V> {
    pub fn new(budget: u64) -> Self {
        Self(Mutex::new(State {
            entries: HashMap::new(),
            order: BTreeMap::new(),
            clock: 0,
            weight: 0,
            budget,
        }))
    }
    fn state(&self) -> MutexGuard<'_, State<K, V>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, key: &K) -> Option<V> {
        let mut guard = self.state();
        let state = &mut *guard;
        let Some(entry) = state.entries.get_mut(key) else {
            Counter::RamMiss.add(1);
            return None;
        };
        if entry.used != state.clock {
            let stored = state.order.remove(&entry.used).expect("cache entry in LRU");
            state.clock += 1;
            entry.used = state.clock;
            state.order.insert(entry.used, stored);
        }
        entry.hit = true;
        Counter::RamHit.add(1);
        Some(entry.value.clone())
    }
    /// Look without counting it as a use.
    pub fn peek(&self, key: &K) -> Option<V> {
        self.state().entries.get(key).map(|e| e.value.clone())
    }
    pub fn contains(&self, key: &K) -> bool {
        self.state().entries.contains_key(key)
    }

    /// Keep a value. Older ones leave to make room; a value larger than the whole
    /// budget is not kept. Returns what left, so handles can be released elsewhere.
    pub fn insert(&self, key: K, value: V, weight: u64) -> Vec<(K, V)> {
        let mut guard = self.state();
        let state = &mut *guard;
        let mut gone = Vec::new();
        if let Some((old_key, old)) = state.entries.remove_entry(&key) {
            state.order.remove(&old.used);
            state.weight -= old.weight;
            gone.push((old_key, old.value));
        }
        if weight > state.budget {
            gone.push((key, value));
            return gone;
        }
        make_room(state, weight, &mut gone);
        state.clock += 1;
        state.weight += weight;
        state.order.insert(state.clock, key.clone());
        state.entries.insert(
            key,
            Entry {
                value,
                weight,
                used: state.clock,
                hit: false,
            },
        );
        gone
    }
    pub fn remove(&self, key: &K) -> Option<V> {
        let mut state = self.state();
        let entry = state.entries.remove(key)?;
        state.order.remove(&entry.used);
        state.weight -= entry.weight;
        Some(entry.value)
    }
    /// Drop everything `keep` turns down. Returns how many of the dropped values had
    /// never been used, which is what prefetching too much looks like.
    pub fn retain(&self, mut keep: impl FnMut(&K, &V) -> bool) -> usize {
        let mut guard = self.state();
        let state = &mut *guard;
        let mut unused = 0;
        let State {
            entries,
            order,
            weight,
            ..
        } = state;
        entries.retain(|k, e| {
            let stay = keep(k, &e.value);
            if !stay {
                order.remove(&e.used);
                *weight -= e.weight;
                unused += usize::from(!e.hit);
            }
            stay
        });
        unused
    }
    pub fn set_budget(&self, budget: u64) -> Vec<(K, V)> {
        let mut guard = self.state();
        guard.budget = budget;
        let mut gone = Vec::new();
        make_room(&mut guard, 0, &mut gone);
        gone
    }
    pub fn clear(&self) {
        let mut state = self.state();
        state.entries.clear();
        state.order.clear();
        state.weight = 0;
    }
    pub fn stats(&self) -> RamStats {
        let state = self.state();
        RamStats {
            entries: state.entries.len(),
            bytes: state.weight,
            budget: state.budget,
        }
    }
}
fn make_room<K: Eq + Hash, V>(state: &mut State<K, V>, extra: u64, gone: &mut Vec<(K, V)>) {
    let available = state.budget - extra;
    while state.weight > available {
        let Some((_, key)) = state.order.pop_first() else {
            break;
        };
        if let Some(entry) = state.entries.remove(&key) {
            state.weight -= entry.weight;
            gone.push((key, entry.value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn least_recently_used_leaves_first() {
        let cache = RamCache::new(100);
        for n in 0..4 {
            cache.insert(n, n, 25);
        }
        assert_eq!(cache.get(&0), Some(0));
        let gone = cache.insert(9, 9, 40);
        assert_eq!(gone.iter().map(|g| g.0).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(cache.insert(10, 10, 101).len(), 1);
        assert!(!cache.contains(&10));
        assert_eq!(cache.retain(|k, _| *k == 0), 2);
        assert_eq!(
            cache.stats(),
            RamStats {
                entries: 1,
                bytes: 25,
                budget: 100
            }
        );
        assert_eq!(cache.set_budget(10).len(), 1);
    }
    #[test]
    fn replacement_returns_the_displaced_handle_and_counts_only_the_new_value() {
        let cache = RamCache::new(8);
        cache.insert("page", 1, 6);
        cache.insert("cover", 2, 2);
        assert_eq!(cache.insert("page", 3, 5), [("page", 1)]);
        assert_eq!(cache.stats().bytes, 7);
        assert_eq!(cache.get(&"page"), Some(3));
        assert_eq!(cache.set_budget(5), [("cover", 2)]);
        assert_eq!(cache.retain(|_, _| false), 0);
    }

    #[test]
    fn large_weights_cannot_wrap_past_the_budget() {
        let cache = RamCache::new(u64::MAX);
        cache.insert(1, (), u64::MAX);
        assert_eq!(cache.insert(2, (), 1), [(1, ())]);
        assert_eq!(cache.stats().bytes, 1);
    }

    proptest! {
        #[test]
        fn never_over_budget(ops in proptest::collection::vec((0..20u8, 0..60u64, any::<bool>()), 1..200)) {
            let cache = RamCache::new(120);
            for (key, weight, read) in ops {
                if read { cache.get(&key); } else { cache.insert(key, (), weight); }
                let state = cache.state();
                let sum: u64 = state.entries.values().map(|e| e.weight).sum();
                prop_assert_eq!(sum, state.weight);
                prop_assert!(sum <= 120);
                prop_assert_eq!(state.order.len(), state.entries.len());
            }
        }
    }
}
