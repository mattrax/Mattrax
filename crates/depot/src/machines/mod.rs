//! Sans-IO server state machines and their storage encodings.

pub mod apple_command;
pub mod device;
pub mod device_action;
pub mod tenant;

pub use mttx_machine::Transition as MachineTransition;
pub use mttx_machine::run as machine_run;

use mttx_domain::{Entropy, Timestamp};
use time::OffsetDateTime;

pub struct DomainEntropy<'a>(pub &'a dyn Entropy);

impl mttx_machine::Entropy for DomainEntropy<'_> {
    fn fill_bytes(&self, dst: &mut [u8]) {
        self.0.fill_bytes(dst);
    }
}

pub struct NoEntropy;

impl mttx_machine::Entropy for NoEntropy {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(0);
    }
}

pub fn no_entropy() -> &'static dyn mttx_machine::Entropy {
    static NO_ENTROPY: NoEntropy = NoEntropy;
    &NO_ENTROPY
}

pub fn machine_cx(now: Timestamp) -> mttx_machine::Cx<'static> {
    mttx_machine::Cx {
        now: machine_now(now),
        entropy: no_entropy(),
    }
}

pub fn machine_now(now: Timestamp) -> OffsetDateTime {
    now.to_offset_date_time()
}

pub fn timestamp(now: OffsetDateTime) -> Timestamp {
    Timestamp::from_offset_date_time(now)
}

#[cfg(test)]
mod specs;
#[cfg(test)]
mod tests;
