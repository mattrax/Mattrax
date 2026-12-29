//! Apple enrollment (05): single-use enrollment, and a device the server holds
//! no record for answers only Authenticate.

use crate::apple::Raw;
use crate::base::failure::Failure;
use crate::world::DeviceModel;

/// A check-in from a device the server holds no record for is answered only
/// for Authenticate: any other message is refused as an unknown device.
pub(crate) fn judge_unrecorded_checkin(
    device: &DeviceModel,
    message_type: &str,
    reply: &Raw,
) -> Result<(), Failure> {
    if device.server().is_some() || message_type == "Authenticate" {
        return Ok(());
    }
    if reply.status != 400 || reply.code().as_deref() != Some("unknown-device") {
        return Err(Failure::new(
            "unknown-device",
            format!(
                "a device with no record sent {message_type}, answered {}",
                reply.describe()
            ),
        ));
    }
    Ok(())
}
