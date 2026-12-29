//! The system properties, one module per owning part (plan 13). A failure
//! names its property. `World::check` runs them after every step, once the
//! step's background work has drained; the request wrapper (`World::finish`)
//! judges every response as it arrives; liveness runs once after healing.

pub(crate) mod access;

pub(crate) mod ci;
pub(crate) mod creators;
pub(crate) mod devices;
pub(crate) mod drafts;
pub(crate) mod liveness;
pub(crate) mod quiet;
pub(crate) mod saml;
pub(crate) mod services;
pub(crate) mod sessions;
pub(crate) mod stored;
