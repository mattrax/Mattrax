//! Signing in to a Mattrax account on Cloud Services with the device flow.

use crate::error::Error;
use crate::host::context::Context;
use crate::host::credentials::StoredAccount;
use crate::machines::AccountFlow;
use crate::remote::services::Services;
use crate::signin::{AccountRemote, Notice, sign_in_to};

/// Signs in to the Mattrax account at the context's Cloud Services and stores
/// it in place of any earlier one. `announce` receives the code and the link
/// to confirm it at, once.
pub async fn sign_in_account(
    context: &Context,
    mut announce: impl FnMut(&str, &str),
) -> Result<StoredAccount, Error> {
    let notify = |notice: Notice<'_>| {
        if let Notice::Handoff(handoff) = notice {
            announce(&handoff.user_code, &handoff.verification_uri_complete);
        }
    };
    let remote = AccountRemote {
        services: Services::from_context(context)?,
    };
    sign_in_to::<AccountFlow, _>(context, remote, (), notify).await
}
