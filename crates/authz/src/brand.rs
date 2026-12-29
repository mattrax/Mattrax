//! The Mattrax brand and the grant alias built on it.

use grant::Brand;

use crate::{Identity, Tenant};

/// The brand of Mattrax's grants. Its field is crate-private, so only this
/// crate can build one, and only [`Authority`](crate::Authority) holds a minter
/// for it.
pub struct MattraxAuthority(pub(crate) ());

impl Brand for MattraxAuthority {}

/// A grant under Mattrax's brand: proof that principal `P` holds requirement
/// `R` within scope `S`. The scope defaults to a live [`Tenant`] and the
/// principal to an [`Identity`].
pub type Grant<R, S = Tenant, P = Identity> = grant::Grant<R, P, S, MattraxAuthority>;
