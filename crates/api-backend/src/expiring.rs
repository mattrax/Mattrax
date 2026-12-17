//! Bounded in-memory caches with explicit expiry times.
//!
//! These maps hold transient authentication state (passkey challenges, SSO
//! replay markers, CIMD metadata). Pruning and eviction keep hostile request
//! patterns from growing them without bound.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard};

use mttx_domain::Timestamp;

pub(crate) struct ExpiringMap<K, V> {
    entries: Mutex<HashMap<K, (Timestamp, V)>>,
    max_entries: usize,
}

impl<K: Eq + Hash, V> ExpiringMap<K, V> {
    pub fn new(max_entries: usize) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            max_entries: max_entries.max(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<K, (Timestamp, V)>> {
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn prune(entries: &mut HashMap<K, (Timestamp, V)>, now: Timestamp) {
        entries.retain(|_, (expires_at, _)| *expires_at > now);
    }

    fn ensure_capacity(&self, entries: &mut HashMap<K, (Timestamp, V)>)
    where
        K: Clone,
    {
        if entries.len() < self.max_entries {
            return;
        }
        if let Some(key) = entries
            .iter()
            .min_by_key(|(_, (expires_at, _))| *expires_at)
            .map(|(key, _)| key.clone())
        {
            entries.remove(&key);
        }
    }
}

impl<K: Eq + Hash + Clone, V> ExpiringMap<K, V> {
    pub fn insert(&self, key: K, value: V, expires_at: Timestamp, now: Timestamp) {
        let mut entries = self.lock();
        Self::prune(&mut entries, now);
        if !entries.contains_key(&key) {
            self.ensure_capacity(&mut entries);
        }
        entries.insert(key, (expires_at, value));
    }

    pub fn get(&self, key: &K, now: Timestamp) -> Option<V>
    where
        V: Clone,
    {
        let entries = self.lock();
        entries
            .get(key)
            .filter(|(expires_at, _)| *expires_at > now)
            .map(|(_, value)| value.clone())
    }

    pub fn remove(&self, key: &K, now: Timestamp) -> Option<V> {
        let mut entries = self.lock();
        match entries.remove(key) {
            Some((expires_at, value)) if expires_at > now => Some(value),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.lock().len()
    }
}

impl<K: Eq + Hash + Clone> ExpiringMap<K, ()> {
    /// Insert a marker if no unexpired marker already exists. Returns false
    /// when the key is already present, so callers can detect replays.
    pub fn insert_if_absent(&self, key: K, expires_at: Timestamp, now: Timestamp) -> bool {
        let mut entries = self.lock();
        Self::prune(&mut entries, now);
        if entries.contains_key(&key) {
            return false;
        }
        self.ensure_capacity(&mut entries);
        entries.insert(key, (expires_at, ()));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: i64) -> Timestamp {
        Timestamp::UNIX_EPOCH.add_seconds(seconds)
    }

    #[test]
    fn expiry_boundaries_and_capacity_are_enforced() {
        let map: ExpiringMap<String, u32> = ExpiringMap::new(2);
        map.insert("a".to_owned(), 1, at(10), at(0));
        assert_eq!(map.get(&"a".to_owned(), at(9)), Some(1));
        assert_eq!(map.get(&"a".to_owned(), at(10)), None);

        map.insert("b".to_owned(), 2, at(30), at(5));
        map.insert("c".to_owned(), 3, at(40), at(5));
        assert_eq!(map.len(), 2);
        assert_eq!(map.get(&"b".to_owned(), at(5)), Some(2));
        assert_eq!(map.get(&"c".to_owned(), at(5)), Some(3));

        let set: ExpiringMap<String, ()> = ExpiringMap::new(4);
        assert!(set.insert_if_absent("b".to_owned(), at(50), at(6)));
        assert!(!set.insert_if_absent("b".to_owned(), at(50), at(6)));
        assert!(set.insert_if_absent("b".to_owned(), at(50), at(50)));
    }
}
