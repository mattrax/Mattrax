//! What a module needs to build its part of a world.

use std::sync::Arc;

use mttx_domain::{Clock, Entropy};

use crate::base::config::WorldConfig;
use crate::infra::idp::SimIdp;
use crate::infra::net::Net;

pub(crate) struct Ctx<'a> {
    pub clock: &'a Arc<dyn Clock>,
    pub entropy: &'a Arc<dyn Entropy>,
    pub net: &'a Arc<Net>,
    pub idp: &'a Arc<SimIdp>,
    pub config: WorldConfig,
}
