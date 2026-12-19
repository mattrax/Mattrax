//! OAuth requests and clients, passkeys and session lookups.

use mttx_domain::{
    Email, LoginId, NewOAuthClient, NewOAuthRequest, NewPasskey, OAuthClientSource,
    OAuthRequestStatus, SessionId, SessionKind, SessionPrincipal, TenantId, Timestamp, TokenId,
};

use super::{email, ok, some, unique_bytes};
use crate::{Depot, LoginVerify, NewLogin, NewSession};

pub(super) async fn run(depot: &dyn Depot) {
    oauth_request_is_found_by_id_user_code_and_hashes(depot).await;
    oauth_approve_only_moves_pending_unexpired_requests(depot).await;
    oauth_deny_is_final(depot).await;
    oauth_consume_requires_approval_and_succeeds_once(depot).await;
    oauth_device_approval_without_code_is_consumable(depot).await;
    oauth_user_codes_are_unique(depot).await;
    oauth_poll_time_is_recorded(depot).await;
    oauth_clients_are_unique_and_counted(depot).await;
    passkeys_are_listed_per_email_in_creation_order(depot).await;
    passkey_use_updates_the_sign_count(depot).await;
    token_sessions_match_only_their_own_secret(depot).await;
    revoking_a_session_by_id_is_idempotent_and_blocks_tokens(depot).await;
    expired_access_tokens_and_sessions_do_not_authenticate(depot).await;
    expiry_with_a_utc_offset_compares_by_instant(depot).await;
}

/// Timestamps are stored as text and compared in SQL, so an expiry parsed
/// with a negative offset must be stored as UTC. Written as local time it
/// sorts before "now" and the login looks expired an hour early.
async fn expiry_with_a_utc_offset_compares_by_instant(depot: &dyn Depot) {
    let now = Timestamp::now();
    // One hour from now, written as local time at UTC-10:00.
    let local = now.add_minutes(60 - 600).to_string();
    let utc_body = local
        .strip_suffix('Z')
        .or_else(|| local.strip_suffix("+00:00"))
        .unwrap_or_else(|| panic!("now is not UTC: {local}"));
    let expires_at = match Timestamp::parse(&format!("{utc_body}-10:00")) {
        Ok(timestamp) => timestamp,
        Err(error) => panic!("invalid offset timestamp: {error}"),
    };
    assert_eq!(expires_at, now.add_minutes(60));
    let id = LoginId::generate();
    let code = unique_bytes();
    ok(depot
        .login_create(NewLogin {
            id: id.clone(),
            email: email("offset-login"),
            code_hmac: code,
            created_at: now,
            expires_at,
        })
        .await);
    assert!(
        matches!(
            ok(depot.login_verify(&id, &code).await),
            LoginVerify::Verified { .. }
        ),
        "a login expiring in an hour was treated as expired"
    );
}

fn request_id() -> String {
    format!("oar-{}", TenantId::generate())
}

fn authorization_request(id: &str, now: Timestamp) -> NewOAuthRequest {
    NewOAuthRequest {
        id: id.to_owned(),
        client_id: "mttx-cli".to_owned(),
        client_source: OAuthClientSource::BuiltIn,
        client_snapshot: r#"{"client_name":"Mattrax CLI"}"#.to_owned(),
        redirect_uri: Some("http://127.0.0.1:4321/callback".to_owned()),
        scopes: "account:read tenants:read".to_owned(),
        pkce_challenge: Some("pkce-challenge".to_owned()),
        state: Some("opaque-state".to_owned()),
        device_code_hash: None,
        user_code: None,
        poll_interval: None,
        expires_at: now.add_minutes(10),
        created_at: now,
    }
}

fn device_request(id: &str, user_code: &str, now: Timestamp) -> NewOAuthRequest {
    NewOAuthRequest {
        redirect_uri: None,
        pkce_challenge: None,
        state: None,
        device_code_hash: Some(unique_bytes()),
        user_code: Some(user_code.to_owned()),
        poll_interval: Some(5),
        ..authorization_request(id, now)
    }
}

fn user_code() -> String {
    // Eight characters like the real codes, unique per call.
    let unique = TenantId::generate().as_str().to_uppercase();
    unique[unique.len() - 8..].to_owned()
}

fn session(owner: &Email, now: Timestamp) -> NewSession {
    NewSession {
        email: owner.clone(),
        session_id: SessionId::generate(),
        kind: SessionKind::Browser,
        principal: SessionPrincipal::Account,
        client_id: "mttx-web".to_owned(),
        scopes: "account:read".to_owned(),
        idp: None,
        refresh_id: None,
        refresh_secret_sha256: None,
        access_id: None,
        access_secret_sha256: None,
        created_at: now,
        session_expires_at: now.add_days(1),
        access_expires_at: None,
    }
}

/// A stored browser session the OAuth request can reference.
async fn browser_session(depot: &dyn Depot, owner: &Email, now: Timestamp) -> SessionId {
    let session = session(owner, now);
    let id = session.session_id.clone();
    ok(depot.session_create(session).await);
    id
}

async fn oauth_request_is_found_by_id_user_code_and_hashes(depot: &dyn Depot) {
    let now = Timestamp::now();
    let id = request_id();
    let code = user_code();
    let request = device_request(&id, &code, now);
    let device_code_hash = some(request.device_code_hash, "device code hash");
    ok(depot.oauth_request_create(request.clone()).await);

    let stored = some(ok(depot.oauth_request_get(&id).await), "oauth request");
    assert_eq!(stored.client_id, request.client_id);
    assert_eq!(stored.client_source, OAuthClientSource::BuiltIn);
    assert_eq!(stored.client_snapshot, request.client_snapshot);
    assert_eq!(stored.scopes, request.scopes);
    assert_eq!(stored.status, OAuthRequestStatus::Pending);
    assert_eq!(stored.user_code.as_deref(), Some(code.as_str()));
    assert_eq!(stored.device_code_hash, Some(device_code_hash.to_vec()));
    assert_eq!(stored.poll_interval, Some(5));
    assert_eq!(stored.expires_at, request.expires_at);
    assert_eq!(stored.session_id, None);
    assert_eq!(stored.approved_by, None);

    assert_eq!(
        ok(depot.oauth_request_find_by_user_code(&code).await),
        Some(stored.clone())
    );
    assert_eq!(
        ok(depot
            .oauth_request_find_by_user_code(&code.to_lowercase())
            .await),
        None,
        "user codes are normalised by the caller and matched exactly"
    );
    assert_eq!(
        ok(depot
            .oauth_request_find_by_device_code_hash(&device_code_hash)
            .await),
        Some(stored)
    );
    assert_eq!(ok(depot.oauth_request_get("missing").await), None);
    assert_eq!(
        ok(depot.oauth_request_find_by_code_hash(&unique_bytes()).await),
        None
    );

    let approver = email("oauth-lookup");
    let session = browser_session(depot, &approver, now).await;
    let code_hash = unique_bytes();
    let code_expires_at = now.add_seconds(60);
    let approved = some(
        ok(depot
            .oauth_request_approve(
                &id,
                &session,
                &approver,
                Some(&code_hash),
                Some(code_expires_at),
                now,
            )
            .await),
        "approved request",
    );
    assert_eq!(approved.status, OAuthRequestStatus::CodeIssued);
    assert_eq!(approved.session_id, Some(session));
    assert_eq!(approved.approved_by, Some(approver));
    assert_eq!(approved.code_hash, Some(code_hash.to_vec()));
    assert_eq!(approved.code_expires_at, Some(code_expires_at));
    assert_eq!(
        ok(depot.oauth_request_find_by_code_hash(&code_hash).await),
        Some(approved)
    );
}

async fn oauth_approve_only_moves_pending_unexpired_requests(depot: &dyn Depot) {
    let now = Timestamp::now();
    let approver = email("oauth-approve");
    let session = browser_session(depot, &approver, now).await;

    let expired = request_id();
    ok(depot
        .oauth_request_create(NewOAuthRequest {
            expires_at: now.add_seconds(-1),
            ..authorization_request(&expired, now.add_minutes(-10))
        })
        .await);
    assert_eq!(
        ok(depot
            .oauth_request_approve(&expired, &session, &approver, None, None, now)
            .await),
        None,
        "an expired request cannot be approved"
    );
    assert_eq!(
        ok(depot.oauth_request_deny(&expired, &session, now).await),
        None,
        "an expired request cannot be denied"
    );

    let id = request_id();
    ok(depot
        .oauth_request_create(authorization_request(&id, now))
        .await);
    // Approval exactly at the expiry instant is too late.
    let at_expiry = now.add_minutes(10);
    assert_eq!(
        ok(depot
            .oauth_request_approve(&id, &session, &approver, None, None, at_expiry)
            .await),
        None
    );
    some(
        ok(depot
            .oauth_request_approve(&id, &session, &approver, Some(&unique_bytes()), None, now)
            .await),
        "first approval",
    );
    assert_eq!(
        ok(depot
            .oauth_request_approve(&id, &session, &approver, Some(&unique_bytes()), None, now)
            .await),
        None,
        "a second approval must not replace the issued code"
    );
    assert_eq!(
        ok(depot.oauth_request_deny(&id, &session, now).await),
        None,
        "an approved request cannot be denied"
    );
    assert_eq!(
        ok(depot
            .oauth_request_approve("missing", &session, &approver, None, None, now)
            .await),
        None
    );
}

async fn oauth_deny_is_final(depot: &dyn Depot) {
    let now = Timestamp::now();
    let approver = email("oauth-deny");
    let session = browser_session(depot, &approver, now).await;
    let id = request_id();
    ok(depot
        .oauth_request_create(authorization_request(&id, now))
        .await);
    let denied = some(
        ok(depot.oauth_request_deny(&id, &session, now).await),
        "denied request",
    );
    assert_eq!(denied.status, OAuthRequestStatus::Denied);
    assert_eq!(denied.session_id, Some(session.clone()));
    assert_eq!(denied.approved_by, None);
    assert_eq!(
        ok(depot
            .oauth_request_approve(&id, &session, &approver, None, None, now)
            .await),
        None,
        "a denied request cannot be approved"
    );
    let issued = browser_session(depot, &approver, now).await;
    assert_eq!(
        ok(depot.oauth_request_consume(&id, &issued, now).await),
        None,
        "a denied request cannot be redeemed"
    );
}

async fn oauth_consume_requires_approval_and_succeeds_once(depot: &dyn Depot) {
    let now = Timestamp::now();
    let approver = email("oauth-consume");
    let session = browser_session(depot, &approver, now).await;
    let issued = browser_session(depot, &approver, now).await;
    let id = request_id();
    ok(depot
        .oauth_request_create(authorization_request(&id, now))
        .await);
    assert_eq!(
        ok(depot.oauth_request_consume(&id, &issued, now).await),
        None,
        "a pending request cannot be redeemed"
    );
    some(
        ok(depot
            .oauth_request_approve(&id, &session, &approver, Some(&unique_bytes()), None, now)
            .await),
        "approved request",
    );
    let consumed = some(
        ok(depot.oauth_request_consume(&id, &issued, now).await),
        "consumed request",
    );
    assert_eq!(consumed.status, OAuthRequestStatus::Consumed);
    assert_eq!(consumed.issued_session_id, Some(issued.clone()));
    let replay = browser_session(depot, &approver, now).await;
    assert_eq!(
        ok(depot.oauth_request_consume(&id, &replay, now).await),
        None,
        "an authorization code is single use"
    );
    let stored = some(ok(depot.oauth_request_get(&id).await), "consumed request");
    assert_eq!(stored.issued_session_id, Some(issued));
}

async fn oauth_device_approval_without_code_is_consumable(depot: &dyn Depot) {
    let now = Timestamp::now();
    let approver = email("oauth-device");
    let session = browser_session(depot, &approver, now).await;
    let id = request_id();
    ok(depot
        .oauth_request_create(device_request(&id, &user_code(), now))
        .await);
    let approved = some(
        ok(depot
            .oauth_request_approve(&id, &session, &approver, None, None, now)
            .await),
        "approved device request",
    );
    assert_eq!(approved.status, OAuthRequestStatus::Approved);
    assert_eq!(approved.code_hash, None);
    assert_eq!(approved.code_expires_at, None);
    let issued = browser_session(depot, &approver, now).await;
    some(
        ok(depot.oauth_request_consume(&id, &issued, now).await),
        "consumed device request",
    );
}

async fn oauth_user_codes_are_unique(depot: &dyn Depot) {
    let now = Timestamp::now();
    let code = user_code();
    ok(depot
        .oauth_request_create(device_request(&request_id(), &code, now))
        .await);
    assert!(
        depot
            .oauth_request_create(device_request(&request_id(), &code, now))
            .await
            .is_err(),
        "two device requests must not share a user code"
    );
    // Authorization-code requests have no user code and never collide.
    ok(depot
        .oauth_request_create(authorization_request(&request_id(), now))
        .await);
    ok(depot
        .oauth_request_create(authorization_request(&request_id(), now))
        .await);
}

async fn oauth_poll_time_is_recorded(depot: &dyn Depot) {
    let now = Timestamp::now();
    let id = request_id();
    ok(depot
        .oauth_request_create(device_request(&id, &user_code(), now))
        .await);
    let polled = now.add_seconds(5);
    ok(depot.oauth_request_touch_poll(&id, polled).await);
    assert_eq!(
        some(ok(depot.oauth_request_get(&id).await), "polled request").last_polled_at,
        Some(polled)
    );
    // Touching an unknown request is a no-op, not an error.
    ok(depot.oauth_request_touch_poll("missing", polled).await);
}

async fn oauth_clients_are_unique_and_counted(depot: &dyn Depot) {
    let now = Timestamp::now();
    let before = ok(depot.oauth_client_count().await);
    let client_id = format!(
        "https://client-{}.example.test/oauth.json",
        TenantId::generate()
    );
    let client = NewOAuthClient {
        client_id: client_id.clone(),
        metadata: r#"{"client_name":"Example"}"#.to_owned(),
        redirect_uris: r#"["https://example.test/cb"]"#.to_owned(),
        registered_ip: Some("192.0.2.1".to_owned()),
        created_at: now,
    };
    ok(depot.oauth_client_create(client.clone()).await);
    let stored = some(ok(depot.oauth_client_get(&client_id).await), "oauth client");
    assert_eq!(stored.metadata, client.metadata);
    assert_eq!(stored.redirect_uris, client.redirect_uris);
    assert_eq!(ok(depot.oauth_client_count().await), before + 1);
    assert!(
        depot.oauth_client_create(client).await.is_err(),
        "a client id is registered once"
    );
    assert_eq!(ok(depot.oauth_client_count().await), before + 1);
    assert_eq!(
        ok(depot.oauth_client_get(&client_id.to_uppercase()).await),
        None,
        "client ids are case-sensitive"
    );
}

fn passkey(credential_id: &str, owner: &Email, created_at: Timestamp) -> NewPasskey {
    NewPasskey {
        credential_id: credential_id.to_owned(),
        email: owner.clone(),
        public_key: vec![1, 2, 3, 0, 255],
        sign_count: 7,
        transports: Some(r#"["internal"]"#.to_owned()),
        aaguid: None,
        name: "Laptop".to_owned(),
        created_at,
    }
}

async fn passkeys_are_listed_per_email_in_creation_order(depot: &dyn Depot) {
    let now = Timestamp::now();
    let owner = email("passkey-owner");
    let other = email("passkey-other");
    let unique = TenantId::generate();
    // Credential ids are base64url, so ids differing only in case are distinct.
    let newer = format!("cred-{unique}-a");
    let older = format!("cred-{unique}-A");
    ok(depot.passkey_create(passkey(&newer, &owner, now)).await);
    ok(depot
        .passkey_create(passkey(&older, &owner, now.add_seconds(-60)))
        .await);
    ok(depot
        .passkey_create(passkey(&format!("cred-{unique}-other"), &other, now))
        .await);

    let listed: Vec<String> = ok(depot.passkey_list_for(&owner).await)
        .into_iter()
        .map(|record| record.credential_id)
        .collect();
    assert_eq!(listed, vec![older.clone(), newer.clone()]);

    let stored = some(ok(depot.passkey_get(&newer).await), "passkey");
    assert_eq!(stored.email, owner);
    assert_eq!(stored.public_key, vec![1, 2, 3, 0, 255]);
    assert_eq!(stored.sign_count, 7);
    assert_eq!(stored.transports.as_deref(), Some(r#"["internal"]"#));
    assert!(
        depot
            .passkey_create(passkey(&newer, &other, now))
            .await
            .is_err(),
        "a credential id belongs to one account"
    );
    assert!(ok(depot.passkey_list_for(&email("passkey-none")).await).is_empty());
}

async fn passkey_use_updates_the_sign_count(depot: &dyn Depot) {
    let now = Timestamp::now();
    let owner = email("passkey-use");
    let id = format!("cred-{}", TenantId::generate());
    ok(depot.passkey_create(passkey(&id, &owner, now)).await);
    assert!(ok(depot
        .passkey_update_use(&id, u64::from(u32::MAX), now)
        .await));
    assert_eq!(
        some(ok(depot.passkey_get(&id).await), "used passkey").sign_count,
        u64::from(u32::MAX)
    );
    assert!(!ok(depot.passkey_update_use("missing", 1, now).await));
}

struct Tokens {
    session: SessionId,
    access_id: TokenId,
    access_secret: [u8; 32],
    refresh_id: TokenId,
    refresh_secret: [u8; 32],
}

async fn session_with_tokens(
    depot: &dyn Depot,
    owner: &Email,
    created_at: Timestamp,
    session_expires_at: Timestamp,
    access_expires_at: Timestamp,
) -> Tokens {
    let tokens = Tokens {
        session: SessionId::generate(),
        access_id: TokenId::generate(),
        access_secret: unique_bytes(),
        refresh_id: TokenId::generate(),
        refresh_secret: unique_bytes(),
    };
    ok(depot
        .session_create(NewSession {
            session_id: tokens.session.clone(),
            kind: SessionKind::OAuth,
            client_id: "mttx-cli".to_owned(),
            refresh_id: Some(tokens.refresh_id.clone()),
            refresh_secret_sha256: Some(tokens.refresh_secret),
            access_id: Some(tokens.access_id.clone()),
            access_secret_sha256: Some(tokens.access_secret),
            session_expires_at,
            access_expires_at: Some(access_expires_at),
            ..session(owner, created_at)
        })
        .await);
    tokens
}

async fn token_sessions_match_only_their_own_secret(depot: &dyn Depot) {
    let now = Timestamp::now();
    let owner = email("token-session");
    let tokens =
        session_with_tokens(depot, &owner, now, now.add_days(1), now.add_minutes(15)).await;

    let by_access = some(
        ok(depot
            .access_token_session(&tokens.access_id, &tokens.access_secret)
            .await),
        "session for access token",
    );
    assert_eq!(by_access.id, tokens.session);
    assert_eq!(by_access.email, owner);
    assert_eq!(by_access.client_id, "mttx-cli");
    assert_eq!(by_access.scope_list(), vec!["account:read".to_owned()]);
    assert_eq!(
        ok(depot
            .refresh_token_session(&tokens.refresh_id, &tokens.refresh_secret)
            .await),
        Some(by_access.clone())
    );
    assert_eq!(
        ok(depot.session_get(&tokens.session).await),
        Some(by_access)
    );

    assert_eq!(
        ok(depot
            .access_token_session(&tokens.access_id, &tokens.refresh_secret)
            .await),
        None,
        "wrong secret"
    );
    assert_eq!(
        ok(depot
            .access_token_session(&tokens.refresh_id, &tokens.refresh_secret)
            .await),
        None,
        "a refresh token is not an access token"
    );
    assert_eq!(
        ok(depot
            .refresh_token_session(&tokens.access_id, &tokens.access_secret)
            .await),
        None,
        "an access token is not a refresh token"
    );
    assert_eq!(ok(depot.session_get(&SessionId::generate()).await), None);
}

async fn revoking_a_session_by_id_is_idempotent_and_blocks_tokens(depot: &dyn Depot) {
    let now = Timestamp::now();
    let tokens = session_with_tokens(
        depot,
        &email("revoke-by-id"),
        now,
        now.add_days(1),
        now.add_minutes(15),
    )
    .await;
    assert!(ok(depot.session_revoke_by_id(&tokens.session, now).await));
    assert!(
        !ok(depot
            .session_revoke_by_id(&tokens.session, now.add_seconds(5))
            .await),
        "a second revoke reports nothing changed"
    );
    let revoked = some(ok(depot.session_get(&tokens.session).await), "session");
    assert_eq!(
        revoked.revoked_at,
        Some(now),
        "the first revocation time is kept"
    );
    assert_eq!(
        ok(depot
            .token_authenticate(&tokens.access_id, &tokens.access_secret)
            .await),
        None
    );
    // Lookups still find the revoked session so revocation stays idempotent.
    assert!(
        ok(depot
            .access_token_session(&tokens.access_id, &tokens.access_secret)
            .await)
        .is_some()
    );
    assert!(!ok(depot
        .session_revoke_by_id(&SessionId::generate(), now)
        .await));
}

async fn expired_access_tokens_and_sessions_do_not_authenticate(depot: &dyn Depot) {
    let now = Timestamp::now();
    let owner = email("expired-tokens");
    let expired_access = session_with_tokens(
        depot,
        &owner,
        now.add_minutes(-30),
        now.add_days(1),
        now.add_seconds(-1),
    )
    .await;
    assert_eq!(
        ok(depot
            .token_authenticate(&expired_access.access_id, &expired_access.access_secret)
            .await),
        None,
        "an expired access token"
    );
    let expired_session = session_with_tokens(
        depot,
        &owner,
        now.add_days(-2),
        now.add_seconds(-1),
        now.add_minutes(15),
    )
    .await;
    assert_eq!(
        ok(depot
            .token_authenticate(&expired_session.access_id, &expired_session.access_secret)
            .await),
        None,
        "a live access token of an expired session"
    );
}
