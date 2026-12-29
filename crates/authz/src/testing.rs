//! Grants for tests. Compiled only with the `testing` feature, which the release
//! server must not enable: it mints grants without a check.

use grant::{Minter, Requirement};

use crate::{Grant, MattraxAuthority};

/// Mints a grant with no check. Use it only in tests and simulations.
pub fn mint<R: Requirement, S, P>(principal: P, scope: S) -> Grant<R, S, P> {
    Minter::new(MattraxAuthority(())).mint(principal, scope)
}
