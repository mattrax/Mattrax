//! Injectable sources of randomness and identifiers.
//!
//! Time comes from `Clock` and randomness from `Entropy`. Production uses
//! the operating system's generator; the test world uses a seeded one, so every
//! ID and secret it creates replays from its seed.

use std::convert::Infallible;

use rand::{TryCryptoRng, TryRng};

use crate::Clock;

/// A source of random bytes.
pub trait Entropy: Send + Sync + 'static {
    fn fill_bytes(&self, dst: &mut [u8]);
}

/// The operating system's random number generator.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemEntropy;

impl Entropy for SystemEntropy {
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the production entropy source"
    )]
    fn fill_bytes(&self, dst: &mut [u8]) {
        rand::fill(dst);
    }
}

/// Adapts an `Entropy` source to the `rand` traits, for key generation.
#[derive(Clone, Copy)]
pub struct EntropyRng<'a>(&'a dyn Entropy);

impl<'a> EntropyRng<'a> {
    pub fn new(entropy: &'a dyn Entropy) -> Self {
        Self(entropy)
    }
}

impl TryRng for EntropyRng<'_> {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        let mut bytes = [0; 4];
        self.0.fill_bytes(&mut bytes);
        Ok(u32::from_le_bytes(bytes))
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        let mut bytes = [0; 8];
        self.0.fill_bytes(&mut bytes);
        Ok(u64::from_le_bytes(bytes))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        self.0.fill_bytes(dst);
        Ok(())
    }
}

impl TryCryptoRng for EntropyRng<'_> {}

/// A ULID whose timestamp comes from `clock` and whose 80 random bits come
/// from `entropy`.
pub fn new_ulid(clock: &dyn Clock, entropy: &dyn Entropy) -> ulid::Ulid {
    let millis = u64::try_from(clock.now().unix_millis()).unwrap_or(0);
    let mut random = [0; 16];
    entropy.fill_bytes(&mut random[6..]);
    ulid::Ulid::from_parts(millis, u128::from_be_bytes(random))
}

/// A typed identifier built from the injected clock and entropy.
pub trait Identifier: Sized {
    fn generate(clock: &dyn Clock, entropy: &dyn Entropy) -> Self;
}
