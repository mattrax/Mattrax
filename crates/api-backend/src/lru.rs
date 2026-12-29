//! A bounded least-recently-used map for the server's in-memory caches.

use std::collections::BTreeMap;

pub(crate) struct Lru<K, V> {
    capacity: usize,
    clock: u64,
    entries: BTreeMap<K, (u64, V)>,
    order: BTreeMap<u64, K>,
}

impl<K: Ord + Clone, V: Clone> Lru<K, V> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            clock: 0,
            entries: BTreeMap::new(),
            order: BTreeMap::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        let (used, value) = self.entries.get_mut(key)?;
        self.order.remove(used);
        self.clock += 1;
        *used = self.clock;
        self.order.insert(self.clock, key.clone());
        Some(value.clone())
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        if let Some((used, _)) = self.entries.remove(&key) {
            self.order.remove(&used);
        }
        if self.entries.len() >= self.capacity
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.entries.remove(&oldest);
        }
        self.clock += 1;
        self.order.insert(self.clock, key.clone());
        self.entries.insert(key, (self.clock, value));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use super::Lru;

    #[test]
    fn lru_tracks_recency_within_capacity() {
        const CAPACITY: usize = 4;
        let mut lru = Lru::new(CAPACITY);
        let mut model: Vec<u8> = Vec::new();
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for step in 0..2_000_u32 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let key = u8::try_from(seed % 9).unwrap_or_default();
            if seed.is_multiple_of(3) {
                let value = Arc::new(step);
                lru.insert(key, Arc::clone(&value));
                model.retain(|k| *k != key);
                if model.len() == CAPACITY {
                    model.remove(0);
                }
                model.push(key);
                let got = lru.get(&key).expect("a key just inserted is present");
                assert!(Arc::ptr_eq(&got, &value));
                model.retain(|k| *k != key);
                model.push(key);
            } else {
                let expected = model.contains(&key);
                assert_eq!(lru.get(&key).is_some(), expected);
                if expected {
                    model.retain(|k| *k != key);
                    model.push(key);
                }
            }
            assert!(lru.entries.len() <= CAPACITY);
            assert_eq!(lru.entries.len(), model.len());
        }
    }
}
