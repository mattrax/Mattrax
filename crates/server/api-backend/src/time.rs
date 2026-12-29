//! Conversions between the server's timestamps and system time.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mttx_domain::Timestamp;

pub(crate) fn timestamp(time: SystemTime) -> Option<Timestamp> {
    let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Timestamp::from_unix_timestamp(i64::try_from(seconds).ok()?).ok()
}

pub(crate) fn system_time(timestamp: Timestamp) -> SystemTime {
    let seconds = timestamp.unix_timestamp().max(0) as u64;
    UNIX_EPOCH + Duration::from_secs(seconds)
}
