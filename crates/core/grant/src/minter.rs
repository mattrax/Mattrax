//! The only way to make a grant.

use std::marker::PhantomData;

use crate::{Denied, Grant, Holds, Requirement};

/// The marker a crate defines to own its grants.
///
/// Give the brand a private field, such as `pub struct Authority(());`, so
/// only the defining module can construct it. That module then controls every
/// [`Minter`] for the brand, and so every grant issued under it.
pub trait Brand: 'static {}

/// Mints grants under brand `B`. Only code that can build a `B` can build a
/// `Minter<B>`.
pub struct Minter<B: Brand>(PhantomData<fn() -> B>);

impl<B: Brand> Minter<B> {
    /// Takes the brand value, which only the brand's defining module can build.
    pub fn new(_brand: B) -> Self {
        Self(PhantomData)
    }

    /// Mints a grant without checking a held set. Use it only where the
    /// requirement was established another way, such as a held lease.
    pub fn mint<R: Requirement, P, S>(&self, principal: P, scope: S) -> Grant<R, P, S, B> {
        Grant::new(principal, scope)
    }

    /// Checks `R` against `held`, and mints a grant only if it holds.
    pub fn check_and_mint<R: Requirement, P, S, H: Holds + ?Sized>(
        &self,
        held: &H,
        principal: P,
        scope: S,
    ) -> Result<Grant<R, P, S, B>, Denied> {
        R::check(held)?;
        Ok(self.mint(principal, scope))
    }
}
