//! Values fetched from a URL or issuer, kept per key and fetch policy.
//!
//! A copy is reused for `TTL_SECONDS`. A refetch of a key happens at most once
//! every `REFETCH_SECONDS`. Failed fetches aren't kept.

use std::collections::BTreeMap;
use std::future::Future;

use mttx_domain::Timestamp;
use mttx_egress::Policy;
use tokio::sync::RwLock;

pub const TTL_SECONDS: i64 = 600;
pub const REFETCH_SECONDS: i64 = 60;

#[derive(Clone, Debug)]
struct Entry<T> {
    value: T,
    fetched_at: Timestamp,
}

#[derive(Debug)]
pub struct FetchCache<T> {
    entries: RwLock<BTreeMap<(String, Policy), Entry<T>>>,
}

impl<T> Default for FetchCache<T> {
    fn default() -> Self {
        Self {
            entries: RwLock::new(BTreeMap::new()),
        }
    }
}

fn age(now: Timestamp, fetched_at: Timestamp) -> i64 {
    now.unix_timestamp() - fetched_at.unix_timestamp()
}

impl<T: Clone> FetchCache<T> {
    /// The copy for `key` while it's younger than `TTL_SECONDS`, else a fresh fetch.
    pub async fn get<E, F, Fut>(
        &self,
        key: &str,
        policy: Policy,
        now: Timestamp,
        fetch: F,
    ) -> Result<T, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let key = (key.to_owned(), policy);
        if let Some(entry) = self.entries.read().await.get(&key)
            && (0..TTL_SECONDS).contains(&age(now, entry.fetched_at))
        {
            return Ok(entry.value.clone());
        }
        self.store(key, now, fetch).await
    }

    /// A fresh fetch of `key`, or `None` when its copy is younger than `REFETCH_SECONDS`.
    pub async fn refetch<E, F, Fut>(
        &self,
        key: &str,
        policy: Policy,
        now: Timestamp,
        fetch: F,
    ) -> Result<Option<T>, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let key = (key.to_owned(), policy);
        if let Some(entry) = self.entries.read().await.get(&key)
            && (0..REFETCH_SECONDS).contains(&age(now, entry.fetched_at))
        {
            return Ok(None);
        }
        self.store(key, now, fetch).await.map(Some)
    }

    async fn store<E, F, Fut>(
        &self,
        key: (String, Policy),
        now: Timestamp,
        fetch: F,
    ) -> Result<T, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let value = fetch().await?;
        self.entries.write().await.insert(
            key,
            Entry {
                value: value.clone(),
                fetched_at: now,
            },
        );
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tear_pbt::test]
    fn refetches_are_a_minute_apart_and_reused_copies_are_younger_than_the_ttl(
        steps: Vec<(u16, bool, u8)>,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let cache = FetchCache::<i64>::default();
            let mut now = 1_800_000_000_i64;
            let mut last_fetch: BTreeMap<u8, i64> = BTreeMap::new();
            for (advance, refetch, key) in steps {
                now += i64::from(advance % 900);
                let at = Timestamp::from_unix_timestamp(now).unwrap();
                let key = key % 3;
                let name = key.to_string();
                if refetch {
                    let found = cache
                        .refetch(&name, Policy::Safe, at, || async { Ok::<_, ()>(now) })
                        .await
                        .unwrap();
                    match found {
                        Some(fetched) => {
                            assert_eq!(fetched, now);
                            assert!(
                                last_fetch
                                    .get(&key)
                                    .is_none_or(|last| now - last >= REFETCH_SECONDS)
                            );
                            last_fetch.insert(key, now);
                        }
                        None => assert!(
                            last_fetch
                                .get(&key)
                                .is_some_and(|last| now - last < REFETCH_SECONDS)
                        ),
                    }
                } else {
                    let value = cache
                        .get(&name, Policy::Safe, at, || async { Ok::<_, ()>(now) })
                        .await
                        .unwrap();
                    assert!((0..TTL_SECONDS).contains(&(now - value)));
                    if value == now {
                        last_fetch.insert(key, now);
                    }
                }
            }
        });
    }
}
