//! Brand-gated proofs that a principal holds what a requirement asks for.
//!
//! A [`Grant<R, P, S, B>`] proves that principal `P` satisfies requirement `R`
//! within scope `S`, under brand `B`. Nothing outside this crate builds one
//! directly. A [`Minter<B>`] builds grants for its brand, and only the code
//! that defines a brand can build a `Minter` for it. The brand is therefore the
//! authority: a grant is evidence that the brand's own code checked it.
//!
//! # Brands
//!
//! Define the brand in a module and keep its field private:
//!
//! ```
//! mod authority {
//!     pub struct Authority(());
//!     impl grant::Brand for Authority {}
//!     pub fn minter() -> grant::Minter<Authority> {
//!         grant::Minter::new(Authority(()))
//!     }
//! }
//!
//! let _minter = authority::minter();
//! ```
//!
//! Code outside the module cannot write `Authority(())`, so it cannot build a
//! `Minter<Authority>`, so it cannot build any `Grant<_, _, _, Authority>`.
//! The `tests/ui` compile-fail tests check both halves of that.
//!
//! # Checking and minting
//!
//! ```
//! use grant::{AnyOf, Capability, Grant, Within, On};
//! use std::collections::BTreeSet;
//!
//! struct SecretsRead;
//! impl Capability for SecretsRead {
//!     const NAME: &'static str = "secrets:read";
//! }
//! struct SecretsWrite;
//! impl Capability for SecretsWrite {
//!     const NAME: &'static str = "secrets:write";
//! }
//! struct DevicesManage;
//! impl Capability for DevicesManage {
//!     const NAME: &'static str = "devices:manage";
//! }
//!
//! mod authority {
//!     pub struct Authority(());
//!     impl grant::Brand for Authority {}
//!     pub fn minter() -> grant::Minter<Authority> {
//!         grant::Minter::new(Authority(()))
//!     }
//! }
//!
//! let minter = authority::minter();
//! let held: BTreeSet<&'static str> = ["secrets:read", "secrets:write"].into_iter().collect();
//!
//! let read = minter
//!     .check_and_mint::<SecretsRead, _, _, _>(&held, "alice", "tenant-1")
//!     .expect("holds secrets:read");
//! assert!(
//!     minter
//!         .check_and_mint::<DevicesManage, _, _, _>(&held, "alice", "tenant-1")
//!         .is_err()
//! );
//! minter
//!     .check_and_mint::<AnyOf<(SecretsRead, DevicesManage)>, _, _, _>(&held, "alice", "tenant-1")
//!     .expect("holds one of the two");
//!
//! let both = minter
//!     .check_and_mint::<(SecretsRead, SecretsWrite), _, _, _>(&held, "alice", "tenant-1")
//!     .expect("holds both");
//! let weaker: Grant<SecretsRead, _, _, _> = both.weaken();
//! assert_eq!(weaker.principal(), &"alice");
//!
//! struct Device {
//!     tenant: &'static str,
//!     id: u32,
//! }
//! impl Within<&'static str> for Device {
//!     fn within(&self, tenant: &&'static str) -> bool {
//!         self.tenant == *tenant
//!     }
//! }
//!
//! let bound: Grant<SecretsRead, &str, On<Device, &str>, authority::Authority> = read
//!     .bind(Device { tenant: "tenant-1", id: 7 })
//!     .expect("the device is in the grant's tenant");
//! assert_eq!(bound.scope().resource().id, 7);
//! ```
//!
//! # Coherence
//!
//! Every capability is a requirement through one blanket impl. Tuples and
//! [`AnyOf`] have their own impls. Those don't overlap, because no downstream
//! crate may implement [`Capability`] or [`Requirement`] for a tuple or for
//! `AnyOf`: both traits and both types are foreign to it. The same reasoning
//! lets this crate use plain tuple impls with no macros.
//!
//! [`Implies`] takes the member position as a type-level index. Two impls
//! for one tuple with different implied members conflict under coherence
//! unless their indices differ.

mod grant;
mod implies;
mod minter;
mod requirement;

#[cfg(test)]
mod tests;

pub use grant::{Grant, Mismatch, On, Within};
pub use implies::{Here, Implies, There};
pub use minter::{Brand, Minter};
pub use requirement::{AnyOf, Capability, Denied, Holds, Requirement, require_any};
