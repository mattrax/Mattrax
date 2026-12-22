//! Hash containers with a fixed seed, for the few places a map's iteration
//! order can't be avoided. Their order is the same in every run and replica.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;

/// `DefaultHasher::new()` uses fixed keys, so every run hashes the same way.
pub type FixedHasher = BuildHasherDefault<DefaultHasher>;

#[expect(
    clippy::disallowed_types,
    reason = "this alias fixes the hasher seed, which is what the rule asks for"
)]
pub type FixedHashMap<K, V> = HashMap<K, V, FixedHasher>;

#[expect(
    clippy::disallowed_types,
    reason = "this alias fixes the hasher seed, which is what the rule asks for"
)]
pub type FixedHashSet<T> = HashSet<T, FixedHasher>;
