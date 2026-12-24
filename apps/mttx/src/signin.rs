//! Terminal side of sign-in: shows the code and link, opens the browser and
//! stores the session or account. The protocols live in `mttx_client::signin`
//! and `mttx_client::account`.

use mttx_client::signin::Notice;
use mttx_client::{KeyStore, Stored, StoredAccount, StoredCredential};
use mttx_domain::TenantId;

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

/// Shows the sign-in code and link, and opens the link.
pub fn announce(user_code: &str, approve_url: &str) {
    println!("Open this URL in your browser and approve the sign-in:");
    println!("  {approve_url}");
    println!("Enter this code on that page: {user_code}");
    open_browser(approve_url);
}

/// Reports a stored sign-in.
pub fn report_stored(credential: &StoredCredential, stored: &Stored) {
    if let Some(error) = &stored.previous_sign_out_error {
        eprintln!("warning: could not end the earlier session on the server: {error}");
    }
    let replaced = if stored.replaced {
        " (replacing the earlier sign-in through this provider)"
    } else {
        ""
    };
    println!(
        "Signed in to {} as {}{replaced}",
        stored.server,
        credential.display_name()
    );
    println!("Provider: {}", credential.provider);
    print_key(credential);
}

/// Prints where a session's key is held.
pub fn print_key(credential: &StoredCredential) {
    let protection = credential.key.protection();
    if protection.hardware_backed() {
        println!("Key: {} (hardware-backed)", protection.name());
    } else {
        println!("Key: {} (not hardware-backed)", protection.name());
    }
}

/// Warns that the sign-in's key is software because the hardware couldn't
/// make one.
pub fn warn_software_key(reason: &str) {
    eprintln!("warning: using a software key: {reason}");
}

/// Signs in to `server` and stores the session in place of any earlier one
/// through the same provider. With `tenant`, the approval offers that
/// tenant's sign-in options.
pub async fn sign_in_and_store(server: &str, tenant: Option<&TenantId>) -> Result<(), Error> {
    let context = crate::host::context()?;
    let (credential, stored) = mttx_client::signin::sign_in_stored(
        &context,
        server,
        tenant,
        KeyStore::Hardware,
        |notice| match notice {
            Notice::Approve(authorization) => announce(
                &authorization.user_code,
                &authorization.verification_uri_complete,
            ),
            Notice::SoftwareKey { reason } => warn_software_key(reason),
        },
    )
    .await
    .map_err(crate::error::client)?;
    report_stored(&credential, &stored);
    Ok(())
}

/// Signs in to the Mattrax account and stores it.
pub async fn sign_in_account() -> Result<StoredAccount, Error> {
    let context = crate::host::context()?;
    let account = mttx_client::account::sign_in_account(&context, announce)
        .await
        .map_err(crate::error::client)?;
    println!(
        "Signed in to your Mattrax account{} at {}",
        account
            .email
            .as_deref()
            .map(|email| format!(" as {email}"))
            .unwrap_or_default(),
        account.services_url
    );
    Ok(account)
}
