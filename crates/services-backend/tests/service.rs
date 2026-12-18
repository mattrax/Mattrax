#![allow(clippy::unwrap_used)]

mod support;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use services_api::*;
use services_backend::*;
use support::*;

async fn create_with(
    h: &Harness,
    mutate: impl FnOnce(&mut CreateLinkRequest),
) -> Result<CreateLinkResponse, ServiceError> {
    let mut req = create_request();
    mutate(&mut req);
    h.service.create_link(&req, Some(TEST_IP)).await
}

async fn send_with(
    h: &Harness,
    link_id: &str,
    email: &str,
    token: &str,
) -> Result<SendEmailResponse, ServiceError> {
    h.service
        .send_email(
            link_id,
            &SendEmailRequest {
                email: email.into(),
                turnstile_token: token.into(),
            },
            Some(TEST_IP),
        )
        .await
}

#[tokio::test]
async fn create_link_validates_and_stores_only_token_hashes() {
    let h = harness();
    let r = create_link(&h).await;
    assert!(!r.link_id.is_empty());
    assert!(!r.poll_token.is_empty());
    assert_eq!(
        r.verification_url,
        format!("https://services.example/link/{}", r.link_id)
    );
    assert_eq!(r.expires_at, START_TIME + LINK_TTL_SECONDS);

    let link = h.store.link(&r.link_id).expect("stored link");
    assert_eq!(link.state, LINK_STATE_PENDING);
    assert_eq!(link.csr_der, test_csr_der());
    assert_eq!(link.csr_sha256, sha256_hex(test_csr_der()));
    assert_eq!(link.tenant_name, "Acme School");
    assert_eq!(link.server_origin, "https://mdm.acme.example");
    assert_eq!(link.poll_token_hash, hash_token(&r.poll_token));
    assert_ne!(link.poll_token_hash, r.poll_token);
    assert_eq!(link.created_at, START_TIME);
    assert_eq!(link.expires_at, START_TIME + LINK_TTL_SECONDS);
    assert!(link.plist.is_none());
    assert!(link.verified_email.is_none());

    for csr in [
        "not base64!!!".to_string(),
        STANDARD.encode(b"not a csr"),
        STANDARD.encode(vec![0u8; MAX_CSR_DER_BYTES + 1]),
    ] {
        let err = create_with(&h, |r| r.csr_der = csr.clone())
            .await
            .expect_err("bad csr");
        assert_error(&err, 400, "invalid_csr");
    }
    let err = create_with(&h, |r| r.tenant_name = "   ".into())
        .await
        .expect_err("empty tenant");
    assert_error(&err, 400, "invalid_request");
    let err = create_with(&h, |r| r.tenant_name = "a".repeat(201))
        .await
        .expect_err("long tenant");
    assert_eq!(err.status, 400);
    for origin in [
        "ftp://example.com",
        "https://example.com/path",
        "https://example.com?x=1",
    ] {
        let err = create_with(&h, |r| r.server_origin = origin.into())
            .await
            .expect_err("bad origin");
        assert_error(&err, 400, "invalid_request");
    }
    let response2 = create_with(&h, |r| r.server_origin = "https://example.com/".into())
        .await
        .expect("trailing slash origin");
    assert_eq!(
        h.store
            .link(&response2.link_id)
            .expect("stored link")
            .server_origin,
        "https://example.com"
    );
}

#[tokio::test]
async fn create_link_is_rate_limited_per_ip() {
    let h = harness();
    for _ in 0..CREATE_LIMIT_PER_HOUR {
        create_link(&h).await;
    }
    let err = h
        .service
        .create_link(&create_request(), Some(TEST_IP))
        .await
        .expect_err("rate limited");
    assert_error(&err, 429, "rate_limited");
    let other = h
        .service
        .create_link(&create_request(), Some("203.0.113.11"))
        .await
        .expect("other ip allowed");
    assert!(!other.link_id.is_empty());
}

#[tokio::test]
async fn send_email_validates_input_turnstile_and_hashes_code() {
    let h = harness();
    let link = create_link(&h).await;

    let err = send_email(&h, &link.link_id, "not-an-email")
        .await
        .expect_err("bad email");
    assert_error(&err, 400, "invalid_email");
    assert_eq!(h.turnstile.calls(), 0);
    assert!(h.email.sent().is_empty());

    h.turnstile.set_allow(false);
    let err = send_with(&h, &link.link_id, "admin@example.com", "bad")
        .await
        .expect_err("turnstile false");
    assert_error(&err, 403, "turnstile_failed");
    assert!(h.email.sent().is_empty());
    assert!(h.store.codes().is_empty());

    h.turnstile.set_allow(true);
    let calls_before = h.turnstile.calls();
    let err = send_with(&h, &link.link_id, "admin@example.com", "   ")
        .await
        .expect_err("empty turnstile");
    assert_eq!(err.status, 403);
    assert_eq!(h.turnstile.calls(), calls_before);
    assert!(h.email.sent().is_empty());

    h.turnstile.set_fail(true);
    let err = send_email(&h, &link.link_id, "admin@example.com")
        .await
        .expect_err("turnstile error");
    assert_error(&err, 502, "turnstile_unavailable");
    assert!(h.email.sent().is_empty());
    h.turnstile.set_fail(false);

    let r = send_email(&h, &link.link_id, " Admin@Example.COM ")
        .await
        .expect("send email");
    assert!(r.ok);
    assert_eq!(r.expires_at, START_TIME + CODE_TTL_SECONDS);
    let se = h.email.latest().expect("email sent");
    assert_eq!(se.to, "admin@example.com");
    assert_eq!(se.code.len(), 6);
    assert!(se.code.bytes().all(|byte| byte.is_ascii_digit()));
    assert_eq!(se.tenant_name, "Acme School");
    assert_eq!(
        se.verification_url,
        format!("https://services.example/link/{}", link.link_id)
    );

    let cs = h.store.codes();
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].email, "admin@example.com");
    assert_eq!(cs[0].attempts, 0);
    assert_eq!(cs[0].expires_at, START_TIME + CODE_TTL_SECONDS);
    assert!(cs[0].consumed_at.is_none());
    assert_ne!(cs[0].code_hash, se.code);
    assert_eq!(
        cs[0].code_hash,
        hash_code(&link.link_id, "admin@example.com", &se.code)
    );

    h.email.set_fail(true);
    let err = send_email(&h, &link.link_id, "other@example.com")
        .await
        .expect_err("email failure");
    assert_error(&err, 502, "email_failed");
    assert!(
        h.store
            .codes()
            .iter()
            .filter(|code| code.email == "other@example.com")
            .all(|code| code.consumed_at.is_some())
    );
}

#[tokio::test]
async fn send_email_is_rate_limited_per_link_and_address() {
    let h = harness();
    let link = create_link(&h).await;
    for i in 0..EMAIL_LIMIT_PER_LINK_PER_HOUR {
        send_email(&h, &link.link_id, &format!("user{i}@example.com"))
            .await
            .expect("within link limit");
    }
    let err = send_email(&h, &link.link_id, "extra@example.com")
        .await
        .expect_err("link rate limit");
    assert_error(&err, 429, "rate_limited");

    let h = harness();
    let links = [
        h.create_link_from(&create_request(), Some("203.0.113.20"))
            .await
            .expect("link1"),
        h.create_link_from(&create_request(), Some("203.0.113.21"))
            .await
            .expect("link2"),
    ];
    for _ in 0..EMAIL_LIMIT_PER_ADDRESS_PER_HOUR {
        send_email(&h, &links[0].link_id, "shared@example.com")
            .await
            .expect("within address limit");
    }
    let err = send_email(&h, &links[1].link_id, "shared@example.com")
        .await
        .expect_err("address rate limit");
    assert_error(&err, 429, "rate_limited");
}

#[tokio::test]
async fn verify_code_counts_attempts_and_creates_hashed_session() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let wrong = wrong_code(&code);

    h.turnstile.set_allow(false);
    let err = h
        .service
        .verify_code(
            &link.link_id,
            &VerifyCodeRequest {
                email: "admin@example.com".into(),
                code: code.clone(),
                turnstile_token: "bad".into(),
            },
            Some(TEST_IP),
        )
        .await
        .expect_err("turnstile false");
    assert_eq!(err.status, 403);
    assert_eq!(h.store.codes()[0].attempts, 0);

    h.turnstile.set_allow(true);
    let err = verify(&h, &link.link_id, "admin@example.com", "12")
        .await
        .expect_err("malformed code");
    assert_error(&err, 400, "invalid_code");
    assert_eq!(h.store.codes()[0].attempts, 0);
    let err = verify(&h, &link.link_id, "admin@example.com", wrong)
        .await
        .expect_err("wrong code");
    assert_error(&err, 400, "invalid_code");
    assert!(err.message.contains('4'));
    assert_eq!(h.store.codes()[0].attempts, 1);
    let err = verify(&h, &link.link_id, "admin@example.com", wrong)
        .await
        .expect_err("wrong code again");
    assert!(err.message.contains('3'));
    assert_eq!(h.store.codes()[0].attempts, 2);

    let sess = verify(&h, &link.link_id, "ADMIN@Example.com", &code)
        .await
        .expect("correct code");
    assert!(!sess.session_token.is_empty());
    assert_eq!(sess.expires_at, START_TIME + SESSION_TTL_SECONDS);
    assert_eq!(h.store.session_count(), 1);
    assert_eq!(
        h.store
            .link(&link.link_id)
            .expect("link")
            .verified_email
            .as_deref(),
        Some("admin@example.com")
    );
    assert_eq!(h.store.codes()[0].consumed_at, Some(START_TIME));
    assert_ne!(h.store.codes()[0].code_hash, sess.session_token);
    let err = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect_err("reused code");
    assert_error(&err, 400, "invalid_code");
}

#[tokio::test]
async fn verify_code_locks_out_and_new_codes_reset_it() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    for expected_left in [4, 3, 2, 1] {
        let err = verify(&h, &link.link_id, "admin@example.com", wrong_code(&code))
            .await
            .expect_err("wrong code");
        assert_eq!(err.status, 400);
        assert!(err.message.contains(&expected_left.to_string()));
    }
    let err = verify(&h, &link.link_id, "admin@example.com", wrong_code(&code))
        .await
        .expect_err("last attempt");
    assert_error(&err, 429, "too_many_attempts");
    assert_eq!(h.store.codes()[0].attempts, MAX_CODE_ATTEMPTS);
    let err = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect_err("locked out");
    assert_error(&err, 400, "invalid_code");
    assert_eq!(h.store.session_count(), 0);

    let fr = send_and_code(&h, &link.link_id, "admin@example.com").await;
    verify(&h, &link.link_id, "admin@example.com", &fr)
        .await
        .expect("new code after lockout");
}

#[tokio::test]
async fn new_code_invalidates_previous_code() {
    let h = harness();
    let link = create_link(&h).await;
    let f1 = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let f2 = send_and_code(&h, &link.link_id, "admin@example.com").await;
    if f1 != f2 {
        let err = verify(&h, &link.link_id, "admin@example.com", &f1)
            .await
            .expect_err("old code rejected");
        assert_eq!(err.status, 400);
    }
    verify(&h, &link.link_id, "admin@example.com", &f2)
        .await
        .expect("new code works");
    let cs = h.store.codes();
    assert_eq!(cs.len(), 2);
    assert_eq!(cs[0].consumed_at, Some(START_TIME));
    assert_eq!(cs[1].consumed_at, Some(START_TIME));
}

#[tokio::test]
async fn approve_signs_once_and_status_requires_poll_token() {
    let h = harness();
    let link = create_link(&h).await;
    let pd = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .expect("pending status");
    assert_eq!(pd.state, LINK_STATE_PENDING);
    assert!(pd.plist.is_none());
    assert!(pd.verified_email.is_none());
    let err = h
        .service
        .get_status(&link.link_id, "wrong-token")
        .await
        .expect_err("wrong poll token");
    assert_error(&err, 403, "forbidden");
    let err = h
        .service
        .get_status(&link.link_id, "")
        .await
        .expect_err("missing poll token");
    assert_eq!(err.status, 403);

    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let sess = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("verified");
    assert_eq!(h.signer.calls(), 0);
    for token in ["", "not-a-session"] {
        let err = h
            .approve(&link.link_id, token)
            .await
            .expect_err("bad session");
        assert_eq!(err.status, 401);
    }
    assert_eq!(h.signer.calls(), 0);

    let ap = h
        .approve(&link.link_id, &sess.session_token)
        .await
        .expect("approve");
    assert_eq!(ap.state, LINK_STATE_SIGNED);
    assert_eq!(h.signer.calls(), 1);
    let st = h.store.link(&link.link_id).expect("link");
    assert_eq!(st.state, LINK_STATE_SIGNED);
    assert_eq!(st.signed_at, Some(START_TIME));
    assert_eq!(st.verified_email.as_deref(), Some("admin@example.com"));
    let plist =
        apple_certs::apple_push_csr_plist(h.signer.chain(), test_csr_der(), h.signer.signature())
            .expect("expected plist");
    assert_eq!(st.plist.as_deref(), Some(plist.as_slice()));
    let ag = h
        .approve(&link.link_id, &sess.session_token)
        .await
        .expect("approve idempotent");
    assert_eq!(ag.state, LINK_STATE_SIGNED);
    assert_eq!(h.signer.calls(), 1);
    let r3 = h.store.link(&link.link_id).expect("link").plist;
    assert_eq!(r3, st.plist);

    let st = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .expect("signed status");
    assert_eq!(st.id, link.link_id);
    assert_eq!(st.state, LINK_STATE_SIGNED);
    assert_eq!(st.tenant_name, "Acme School");
    assert_eq!(st.server_origin, "https://mdm.acme.example");
    assert_eq!(st.csr_fingerprint, sha256_hex(test_csr_der()));
    assert_eq!(st.verified_email.as_deref(), Some("admin@example.com"));
    assert_eq!(st.expires_at, link.expires_at);
    assert_eq!(st.plist, Some(STANDARD.encode(&plist)));
}

#[tokio::test]
async fn approve_checks_session_link_and_expiry_and_link_expiry() {
    let h = harness();
    let link = create_link(&h).await;
    let other = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let sess = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("verified");
    let err = h
        .approve(&other.link_id, &sess.session_token)
        .await
        .expect_err("session for other link");
    assert_eq!(err.status, 401);
    assert_eq!(h.signer.calls(), 0);
    h.clock.advance(SESSION_TTL_SECONDS);
    let err = h
        .approve(&link.link_id, &sess.session_token)
        .await
        .expect_err("expired session");
    assert_error(&err, 401, "session_expired");
    assert_eq!(h.signer.calls(), 0);

    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS - 10);
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let sess = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("verified");
    h.clock.advance(20);
    assert!(h.clock.now() >= link.expires_at);
    let err = h
        .approve(&link.link_id, &sess.session_token)
        .await
        .expect_err("expired link");
    assert_error(&err, 410, "link_expired");
    assert_eq!(h.signer.calls(), 0);
    let r4 = h.store.link(&link.link_id).expect("link").state;
    assert_eq!(r4, LINK_STATE_EXPIRED);
}

#[tokio::test]
async fn expired_link_is_marked_expired_and_refuses_sending() {
    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS);
    let err = send_email(&h, &link.link_id, "admin@example.com")
        .await
        .expect_err("expired link");
    assert_error(&err, 410, "link_expired");
    let r5 = h.store.link(&link.link_id).expect("link").state;
    assert_eq!(r5, LINK_STATE_EXPIRED);
    assert!(h.email.sent().is_empty());
    let st = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .expect("expired status");
    assert_eq!(st.state, LINK_STATE_EXPIRED);
    assert!(st.plist.is_none());

    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS);
    let st = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .expect("status marks expired");
    assert_eq!(st.state, LINK_STATE_EXPIRED);
    let r6 = h.store.link(&link.link_id).expect("link").state;
    assert_eq!(r6, LINK_STATE_EXPIRED);
}

#[tokio::test]
async fn approve_propagates_signer_failure_without_signing() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    let sess = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("verified");
    h.signer.set_fail(true);
    let err = h
        .approve(&link.link_id, &sess.session_token)
        .await
        .expect_err("signing failure");
    assert_error(&err, 502, "signing_failed");
    let r7 = h.store.link(&link.link_id).expect("link").state;
    assert_eq!(r7, LINK_STATE_PENDING);
}

#[tokio::test]
async fn health_checks_vendor_chain() {
    let h = harness();
    assert!(h.service.health().is_err());
    let failing = TestSigner::new();
    failing.set_fail(true);
    let bad = ApnsService::new(
        h.store.clone(),
        h.clock.clone(),
        h.email.clone(),
        h.turnstile.clone(),
        failing,
        "https://services.example",
    );
    assert!(bad.health().is_err());
    let good = ApnsService::new(
        h.store.clone(),
        h.clock.clone(),
        h.email.clone(),
        h.turnstile.clone(),
        TestSigner::with_chain(valid_vendor_chain()),
        "https://services.example",
    );
    good.health().expect("valid vendor chain");
}
