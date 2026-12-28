use super::*;

#[derive(Clone)]
pub(crate) struct Stored {
    value: Vec<u8>,
    expires: Timestamp,
}

pub(crate) struct Xorshift(u64);

impl Xorshift {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

pub(crate) async fn test_ephemeral_values(depot: &Depot) {
    for seed in [
        0x9e37_79b9_7f4a_7c15_u64,
        0x2545_f491_4f6c_dd1d,
        0x1234_5678_9abc_def1,
    ] {
        ephemeral_model_run(depot, seed).await;
    }
}

pub(crate) async fn ephemeral_model_run(depot: &Depot, seed: u64) {
    let run = new_id::<TenantId>();
    let kinds: Vec<String> = (0..2)
        .map(|index| format!("prop-kind-{run}-{index}"))
        .collect();
    let keys: Vec<String> = (0..3)
        .map(|index| format!("prop-key-{run}-{index}"))
        .collect();
    let payloads: [&[u8]; 3] = [b"alpha", b"beta", b""];
    let mut rng = Xorshift(seed);
    let mut now = test_now();
    let mut stored: BTreeMap<(usize, usize), Stored> = BTreeMap::new();

    for _ in 0..150 {
        now = now.add_seconds(rng.below(20) as i64);
        let slot = (rng.below(2) as usize, rng.below(3) as usize);
        let (kind, key) = (kinds[slot.0].as_str(), keys[slot.1].as_str());
        let payload = payloads[rng.below(3) as usize];
        let live = stored
            .get(&slot)
            .filter(|entry| entry.expires > now)
            .cloned();
        let live_bytes = live.as_ref().map(|entry| entry.value.clone());
        let expected = if rng.below(2) == 0 {
            live_bytes.clone().unwrap_or_else(|| payload.to_vec())
        } else {
            payload.to_vec()
        };
        let unchanged = live_bytes.as_deref() == Some(expected.as_slice());

        match rng.below(7) {
            0 => {
                let expires = now.add_seconds(rng.below(40) as i64);
                let written = ok(depot
                    .ephemeral_put(kind, key, Expect::Absent, Some((payload, expires)), now)
                    .await);
                assert_eq!(written, live.is_none());
                if written {
                    stored.insert(
                        slot,
                        Stored {
                            value: payload.to_vec(),
                            expires,
                        },
                    );
                }
            }
            1 => assert_eq!(ok(depot.ephemeral_get(kind, key, now).await), live_bytes),
            2 => {
                let expires = now.add_seconds(rng.below(40) as i64);
                let written = ok(depot
                    .ephemeral_put(
                        kind,
                        key,
                        Expect::Unchanged(&expected),
                        Some((payload, expires)),
                        now,
                    )
                    .await);
                assert_eq!(written, unchanged);
                if written {
                    stored.insert(
                        slot,
                        Stored {
                            value: payload.to_vec(),
                            expires,
                        },
                    );
                }
            }
            3 => {
                assert_eq!(ok(depot.ephemeral_take(kind, key, now).await), live_bytes);
                stored.remove(&slot);
            }
            4 => {
                let deleted = ok(depot
                    .ephemeral_put(kind, key, Expect::Unchanged(&expected), None, now)
                    .await);
                assert_eq!(deleted, unchanged);
                if deleted {
                    stored.remove(&slot);
                }
            }
            5 => {
                let expires = now.add_seconds(rng.below(40) as i64);
                if rng.below(2) == 0 {
                    assert!(ok(depot
                        .ephemeral_put(kind, key, Expect::Any, Some((payload, expires)), now)
                        .await));
                    stored.insert(
                        slot,
                        Stored {
                            value: payload.to_vec(),
                            expires,
                        },
                    );
                } else {
                    assert!(ok(depot
                        .ephemeral_put(kind, key, Expect::Any, None, now)
                        .await));
                    stored.remove(&slot);
                }
            }
            _ => {
                let expired = stored.values().filter(|entry| entry.expires <= now).count() as u64;
                assert!(ok(depot.ephemeral_purge(&purge_grant(), now).await) >= expired);
                stored.retain(|_, entry| entry.expires > now);
            }
        }
    }
}
