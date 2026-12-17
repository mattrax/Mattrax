//! Interactive OAuth sign-in flows for the CLI.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_client::{Client, DeviceTokenOutcome, StoredCredential};
use mttx_domain::Timestamp;
use rand::RngCore;
use rand::rngs::OsRng;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use crate::error::Error;

const CLIENT_ID: &str = "mttx-cli";

fn scope_string() -> String {
    mttx_api::ALL_SCOPES
        .iter()
        .map(|scope| scope.name)
        .collect::<Vec<_>>()
        .join(" ")
}

fn random_b64(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    OsRng.fill_bytes(&mut buffer);
    URL_SAFE_NO_PAD.encode(buffer)
}

fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn form_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                if let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3])
                    && let Ok(value) = u8::from_str_radix(hex, 16)
                {
                    out.push(value);
                    index += 3;
                    continue;
                }
                out.push(b'%');
                index += 1;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", url])
        .spawn();
}

async fn finish_grant(
    server: &str,
    grant: mttx_api::OAuthTokenGrant,
) -> Result<StoredCredential, Error> {
    let refresh_token = grant
        .refresh_token
        .ok_or_else(|| "the server did not return a refresh token".to_owned())?;
    let mut me_client = Client::with_token(server, grant.access_token.clone())?;
    let me = me_client.get_me().await?;
    let now = Timestamp::now();
    Ok(StoredCredential::Session {
        email: me.account.email,
        access_token: grant.access_token,
        refresh_token,
        access_expires_at: now.add_seconds(i64::try_from(grant.expires_in).unwrap_or(900)),
        refresh_expires_at: now.add_days(30),
    })
}

/// Sign in with the loopback authorization-code + PKCE flow.
pub async fn sign_in_loopback(server: &str) -> Result<StoredCredential, Error> {
    let mut client = Client::new(server)?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| format!("could not start the local callback listener: {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("could not read the local callback address: {error}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let verifier = random_b64(32);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_b64(16);
    let scope = scope_string();
    let url = format!(
        "{}/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        server.trim_end_matches('/'),
        CLIENT_ID,
        percent_encode(&redirect_uri),
        percent_encode(&scope),
        percent_encode(&state),
        percent_encode(&challenge),
    );
    println!("Open this URL in your browser to sign in:\n{url}");
    open_browser(&url);

    let (mut stream, _) = listener
        .accept()
        .await
        .map_err(|error| format!("could not accept the callback: {error}"))?;
    let mut buffer = [0u8; 8192];
    let read = stream.read(&mut buffer).await.unwrap_or(0);
    let request = String::from_utf8_lossy(&buffer[..read]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    let query = path.split_once('?').map(|(_, query)| query).unwrap_or("");
    let mut code = None;
    let mut returned_state = None;
    let mut error = None;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = form_decode(value);
        match form_decode(key).as_str() {
            "code" => code = Some(value),
            "state" => returned_state = Some(value),
            "error" => error = Some(value),
            "error_description" => {
                if error.is_some() {
                    error = Some(format!("{}: {}", error.unwrap_or_default(), value));
                }
            }
            _ => {}
        }
    }
    let response = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!doctype html><title>Mattrax</title><p>You can close this window and return to the terminal.</p>";
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;

    if let Some(error) = error {
        return Err(format!("sign-in was not completed: {error}").into());
    }
    if returned_state.as_deref() != Some(state.as_str()) {
        return Err("sign-in callback state did not match".into());
    }
    let code = code.ok_or_else(|| "sign-in callback did not include a code".to_owned())?;
    let grant = client
        .oauth_exchange_code(CLIENT_ID, &code, &redirect_uri, &verifier)
        .await?;
    finish_grant(server, grant).await
}

/// Sign in with the device authorization grant (RFC 8628).
pub async fn sign_in_device(server: &str) -> Result<StoredCredential, Error> {
    let mut client = Client::new(server)?;
    let scope = scope_string();
    let authorization = client.oauth_device_authorize(CLIENT_ID, &scope).await?;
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
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
        match client
            .oauth_device_token(CLIENT_ID, &authorization.device_code)
            .await?
        {
            DeviceTokenOutcome::Granted(grant) => return finish_grant(server, grant).await,
            DeviceTokenOutcome::Pending => {}
            DeviceTokenOutcome::SlowDown => interval = interval.saturating_add(5),
            DeviceTokenOutcome::Denied => {
                return Err("sign-in was denied".into());
            }
            DeviceTokenOutcome::Expired => {
                return Err("the device code expired; run `mttx auth login --device` again".into());
            }
        }
    }
}

/// Sign in interactively, choosing loopback or device flow.
pub async fn sign_in(server: &str, device: bool) -> Result<StoredCredential, Error> {
    if device {
        sign_in_device(server).await
    } else {
        sign_in_loopback(server).await
    }
}
