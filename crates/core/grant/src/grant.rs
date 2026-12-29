//! Grants: proofs that a principal satisfies a requirement within a scope.

use std::{fmt, marker::PhantomData};

use crate::implies::Implies;

/// A proof that principal `P` satisfies requirement `R` within scope `S`,
/// issued under brand `B`.
///
/// There is no public constructor. A [`Minter`](crate::Minter) builds grants
/// for its brand, so the brand records who issued the proof. Grants are not
/// `Default` or `Deserialize`, so nothing can produce one without a minter.
pub struct Grant<R, P, S, B> {
    principal: P,
    scope: S,
    _marker: PhantomData<fn() -> (R, B)>,
}

impl<R, P, S, B> Grant<R, P, S, B> {
    pub(crate) fn new(principal: P, scope: S) -> Self {
        Self {
            principal,
            scope,
            _marker: PhantomData,
        }
    }

    /// The principal the grant is for.
    pub fn principal(&self) -> &P {
        &self.principal
    }

    /// The scope the grant covers. After [`bind`](Self::bind), this is an
    /// [`On`] that also carries the bound resource.
    pub fn scope(&self) -> &S {
        &self.scope
    }

    /// Splits the grant into its principal and scope.
    pub fn into_parts(self) -> (P, S) {
        (self.principal, self.scope)
    }

    /// A weaker view of this grant: the same principal and scope, proving `Q`.
    ///
    /// `I` is the member position that implies `Q`. It is usually inferred:
    /// `let read: Grant<SecretsRead, _, _, _> = both.weaken();`
    pub fn weaken<Q, I>(&self) -> Grant<Q, P, S, B>
    where
        R: Implies<Q, I>,
        P: Clone,
        S: Clone,
    {
        Grant::new(self.principal.clone(), self.scope.clone())
    }

    /// Narrows the grant to one resource. The resource must be within the
    /// grant's scope, or the grant is returned in [`Mismatch`].
    pub fn bind<T: Within<S>>(self, resource: T) -> Result<Grant<R, P, On<T, S>, B>, Mismatch> {
        if resource.within(&self.scope) {
            Ok(Grant::new(
                self.principal,
                On {
                    resource,
                    scope: self.scope,
                },
            ))
        } else {
            Err(Mismatch)
        }
    }
}

impl<R, P: Clone, S: Clone, B> Clone for Grant<R, P, S, B> {
    fn clone(&self) -> Self {
        Self::new(self.principal.clone(), self.scope.clone())
    }
}

impl<R, P: fmt::Debug, S: fmt::Debug, B> fmt::Debug for Grant<R, P, S, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("requirement", &std::any::type_name::<R>())
            .field("principal", &self.principal)
            .field("scope", &self.scope)
            .finish()
    }
}

/// A resource that can be checked against a grant's scope.
///
/// An impl claims that `within` is the membership notion the storage layer
/// filters by. A wrong claim lets [`Grant::bind`] accept a resource from
/// another scope.
pub trait Within<S> {
    /// Whether the resource belongs to `scope`.
    fn within(&self, scope: &S) -> bool;
}

/// A resource bound to the scope it was checked against.
///
/// Only [`Grant::bind`] builds one, so the resource is always within the
/// scope returned by [`outer`](Self::outer).
#[derive(Debug, Clone)]
pub struct On<T, S> {
    resource: T,
    scope: S,
}

impl<T, S> On<T, S> {
    /// The bound resource.
    pub fn resource(&self) -> &T {
        &self.resource
    }

    /// The scope the resource was checked against.
    pub fn outer(&self) -> &S {
        &self.scope
    }
}

/// The resource is outside the grant's scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mismatch;

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the resource is outside the grant's scope")
    }
}

impl std::error::Error for Mismatch {}
