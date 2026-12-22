//! Polling for an answer from the server, driven by the `Wait` machine.
//!
//! The machine decides when to poll, when to sleep and when to stop. This
//! shell performs the effects: it calls the poll, sleeps, and feeds the
//! results back in.

use mttx_domain::Timestamp;
use mttx_machine::{Answer, Cx, Entropy as MachineEntropy, Wait, WaitEffect, WaitEvent, WaitFailure, WaitState};
use mttx_machine::run;
use std::time::Duration;
use time::OffsetDateTime;

use crate::context::Context;
use crate::error::Error;

/// How a poll loop ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Polled<T> {
    /// The poll was ready.
    Ready(T),
    /// The other side refused.
    Refused,
    /// The deadline passed first.
    TimedOut,
}

/// Adapts the host's entropy to the machine's `Entropy` trait.
struct MachineRandom<'a>(&'a dyn mttx_domain::Entropy);

impl MachineEntropy for MachineRandom<'_> {
    fn fill_bytes(&self, dst: &mut [u8]) {
        self.0.fill_bytes(dst);
    }
}

fn offset(now: Timestamp) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(now.unix_timestamp()).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

/// Polls with `poll` every `interval` until it is ready, refused, or `deadline`
/// passes. A poll that returns an error ends the loop with that error.
pub async fn until<T>(
    context: &Context,
    interval: Duration,
    deadline: Timestamp,
    mut poll: impl AsyncFnMut() -> Result<Answer<T>, Error>,
) -> Result<Polled<T>, Error> {
    let random = MachineRandom(context.entropy.as_ref());
    let interval = time::Duration::try_from(interval)
        .map_err(|error| Error::Other(format!("invalid poll interval: {error}")))?;
    let mut state: Option<WaitState> = None;
    let mut event = WaitEvent::Start {
        interval,
        deadline: offset(deadline),
    };
    loop {
        let cx = Cx {
            now: offset(context.clock.now()),
            entropy: &random,
        };
        let transition = run::<Wait<T>>(state.as_ref(), event, &cx)
            .map_err(|error| Error::Other(format!("polling failed: {error:?}")))?;
        let (_, next) = transition.into_parts();
        state = next.state;
        let effect = next
            .effects
            .into_iter()
            .next()
            .ok_or_else(|| Error::Other("the wait machine did not say what to do".to_owned()))?;
        event = match effect {
            WaitEffect::Poll => WaitEvent::Answer(poll().await?),
            WaitEffect::Sleep(duration) => {
                let duration = Duration::try_from(duration)
                    .map_err(|error| Error::Other(format!("invalid sleep: {error}")))?;
                tokio::time::sleep(duration).await;
                WaitEvent::Due
            }
            WaitEffect::Done(value) => return Ok(Polled::Ready(value)),
            WaitEffect::Failed(WaitFailure::TimedOut) => return Ok(Polled::TimedOut),
            WaitEffect::Failed(WaitFailure::Refused) => return Ok(Polled::Refused),
        };
    }
}
