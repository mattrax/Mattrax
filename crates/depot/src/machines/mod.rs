//! Sans-IO server state machines and their storage encodings.

pub mod device;
pub mod device_action;
pub mod draft;
pub mod tenant;

pub use mttx_machine::Transition as MachineTransition;
pub use mttx_machine::run as machine_run;

use crate::Error;
use mttx_domain::{Entropy, Timestamp};
use mttx_machine::{Kind, Table};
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

/// A machine whose state is stored in a record of type `R`.
///
/// `load` reads the state a record is in. `store` writes a state the machine
/// produced back into the record, changing only the fields that state carries.
pub trait Stored<R>: Table
where
    Self::State: Clone + Kind,
    Self::Event: Kind,
{
    /// The state the record is in.
    fn load(record: &R) -> Result<Self::State, Error>;

    /// Writes `state` into `record`.
    fn store(record: &mut R, state: &Self::State) -> Result<(), Error>;
}

/// Steps the machine from the state `record` is in.
///
/// Returns `Ok(None)` when the machine refuses `event`. Otherwise returns the
/// record with the next state stored. Its version is unchanged; the writer
/// compares it and advances it.
///
/// # Errors
///
/// Fails when the stored state cannot be read or written, or when the machine
/// deletes a live record. Only the flows that delete a record handle that.
pub fn step<M, R>(record: &R, event: M::Event, now: Timestamp) -> Result<Option<R>, Error>
where
    M: Stored<R>,
    M::State: Clone + Kind,
    M::Event: Kind,
    R: Clone,
{
    let state = M::load(record)?;
    let Ok(transition) = machine_run::<M>(Some(&state), event, &machine_cx(now)) else {
        return Ok(None);
    };
    let next = transition
        .to()
        .cloned()
        .ok_or_else(|| Error::data("machine deleted a live record"))?;
    let mut next_record = record.clone();
    M::store(&mut next_record, &next)?;
    Ok(Some(next_record))
}

#[cfg(test)]
mod specs;
#[cfg(test)]
mod tests;
