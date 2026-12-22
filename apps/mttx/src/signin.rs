//! Sign-in for the CLI: the device flow, bound to a DPoP key made for it.

use std::time::Duration;

use mttx_client::{Client, DeviceTokenOutcome, DpopKey, StoredCredential, StoredKey};

use crate::error::Error;

/// Open a URL in the default browser, ignoring failures: callers always print
/// the URL too.
pub fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", url])
        .spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// Sign in to `server` without a tenant. The session is bound to a new key that
/// is stored with it.
pub async fn sign_in(server: &str) -> Result<StoredCredential, Error> {
    let context = crate::host::context()?;
    let key = DpopKey::generate(context.entropy.as_ref()).map_err(crate::error::msg)?;
    let client = Client::new(server, context)?;

    let authorization = client.device_authorize().await?;
    let target = authorization
        .verification_uri_complete
        .clone()
        .unwrap_or_else(|| authorization.verification_uri.clone());
    println!(
        "Open this URL in your browser and approve the sign-in:\n{target}\nUser code: {}",
        authorization.user_code
    );
    open_browser(&target);

    let mut interval = authorization.interval.max(1);
    loop {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        match client
            .device_token(&key, &authorization.device_code)
            .await?
        {
            DeviceTokenOutcome::Granted(grant) => {
                let session = client.session_with_key(&grant.access_token, &key).await?;
                return Ok(StoredCredential {
                    email: session.email,
                    subject: session.subject,
                    token: grant.access_token,
                    key: StoredKey::from_key(&key),
                });
            }
            DeviceTokenOutcome::Pending => {}
            DeviceTokenOutcome::SlowDown => interval = interval.saturating_add(5),
            DeviceTokenOutcome::Denied => {
                return Err("sign-in was denied".into());
            }
            DeviceTokenOutcome::Expired => {
                return Err("the device code expired; run `mttx auth login` again".into());
            }
        }
    }
}
