//! Terminal side of sign-in: shows the code and link, opens the browser and
//! stores the session. The protocol lives in `mttx_client::signin`.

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

/// Signs in to `server` and stores the session in place of any earlier one.
/// With `tenant`, the approval offers that tenant's sign-in options.
pub async fn sign_in_and_store(server: &str, tenant: Option<&TenantId>) -> Result<(), Error> {
    let context = crate::host::context()?;
    let credential = mttx_client::signin::sign_in(&context, server, tenant, |authorization| {
        let url = &authorization.verification_uri_complete;
        println!("Open this URL in your browser and approve the sign-in:");
        println!("  {url}");
        println!("Enter this code on that page: {}", authorization.user_code);
        open_browser(url);
    })
    .await
    .map_err(crate::error::client)?;
    let account = credential.account().to_owned();
    let stored = mttx_client::store_sign_in(&context, server, credential)
        .await
        .map_err(crate::error::client)?;
    if let Some(error) = &stored.previous_sign_out_error {
        eprintln!("warning: could not end the earlier session on the server: {error}");
    }
    let replaced = if stored.replaced {
        " (replacing the earlier sign-in)"
    } else {
        ""
    };
    println!("Signed in to {} as {account}{replaced}", stored.server);
    Ok(())
}
