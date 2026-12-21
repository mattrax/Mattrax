//! Edge cases of the APNs signing link flow: input validation, binding of codes and
//! sessions, expiry boundaries, rate limits and state transitions.

#![allow(clippy::unwrap_used)]

mod support;

use services_api::*;
use services_backend::*;
use support::*;

async fn create_with_origin(h: &Harness, origin: &str) -> Result<String, ServiceError> {
    let mut request = create_request();
    request.server_origin = origin.into();
    let link = h.create_link_from(&request, Some(&unique_ip())).await?;
    Ok(h.store.link(&link.link_id).unwrap().server_origin)
}

async fn create_with_tenant(h: &Harness, tenant: &str) -> Result<String, ServiceError> {
    let mut request = create_request();
    request.tenant_name = tenant.into();
    let link = h.create_link_from(&request, Some(&unique_ip())).await?;
    Ok(h.store.link(&link.link_id).unwrap().tenant_name)
}

#[tokio::test]
async fn server_origin_is_normalised_to_scheme_host_and_port() {
    let h = harness();
    for (input, stored) in [
        ("  https://mdm.example.com  ", "https://mdm.example.com"),
        (
            "http://mdm.example.com:8080/",
            "http://mdm.example.com:8080",
        ),
        ("https://localhost:65535", "https://localhost:65535"),
        ("http://[::1]:8443", "http://[::1]:8443"),
        ("https://192.0.2.1", "https://192.0.2.1"),
    ] {
        assert_eq!(
            create_with_origin(&h, input).await.unwrap(),
            stored,
            "{input}"
        );
    }
}

#[tokio::test]
async fn server_origin_rejects_anything_but_a_plain_http_origin() {
    let h = harness();
    for origin in [
        "",
        "mdm.example.com",
        "HTTPS://mdm.example.com",
        "javascript://mdm.example.com",
        "https://",
        "https:///",
        "https://admin@mdm.example.com",
        "https://mdm.example.com#frag",
        "https://mdm.example.com:",
        "https://mdm.example.com:0",
        "https://mdm.example.com:65536",
        "https://mdm.example.com:80a",
        "https://mdm.example.com:+80",
        "https://-mdm.example.com",
        "https://mdm..example.com",
        "https://.example.com",
        "https://mdm_example.com",
        "https://mdm.exämple.com",
        "https://mdm example.com",
        "https://mdm.example.com\n/x",
        "https://[::1",
        "https://[]",
        "https://[::1]x",
        "https://[fe80::1%25eth0]",
        "https://mdm.example.com//",
    ] {
        let err = create_with_origin(&h, origin).await.unwrap_err();
        assert_eq!(
            (err.status, err.code),
            (400, "invalid_request"),
            "{origin:?}"
        );
    }

    let too_long = format!(
        "https://{}.example.com",
        "a".repeat(MAX_SERVER_ORIGIN_CHARS)
    );
    let err = create_with_origin(&h, &too_long).await.unwrap_err();
    assert_error(&err, 400, "invalid_request");
}

#[tokio::test]
async fn tenant_name_limit_counts_characters_not_bytes() {
    let h = harness();
    let at_limit = "é".repeat(MAX_TENANT_NAME_CHARS);
    assert_eq!(create_with_tenant(&h, &at_limit).await.unwrap(), at_limit);

    let over = "é".repeat(MAX_TENANT_NAME_CHARS + 1);
    let err = create_with_tenant(&h, &over).await.unwrap_err();
    assert_error(&err, 400, "invalid_request");

    assert_eq!(
        create_with_tenant(&h, "  Acme School  ").await.unwrap(),
        "Acme School"
    );
}

#[tokio::test]
async fn tenant_name_rejects_control_characters_that_could_inject_email_headers() {
    let h = harness();
    for name in [
        "Acme\r\nBcc: attacker@example.com",
        "Acme\nSchool",
        "Acme\0",
        "Acme\u{7f}",
    ] {
        let err = create_with_tenant(&h, name).await.unwrap_err();
        assert_eq!((err.status, err.code), (400, "invalid_request"), "{name:?}");
    }
}

#[tokio::test]
async fn csr_must_be_a_valid_csr_in_unwrapped_standard_base64() {
    let h = harness();

    let mut request = create_request();
    request.csr_der = format!("\n  {}  \n", test_csr_b64());
    h.create_link_from(&request, Some(TEST_IP))
        .await
        .expect("surrounding whitespace is trimmed");

    let b64 = test_csr_b64();
    let (first, rest) = b64.split_at(64);
    for csr in [
        String::new(),
        "   ".into(),
        format!("{first}\n{rest}"),
        b64.trim_end_matches('=')
            .replace('+', "-")
            .replace('/', "_"),
        "A".repeat(24 * 1024 + 4),
    ] {
        let mut request = create_request();
        request.csr_der = csr;
        let err = h
            .create_link_from(&request, Some(TEST_IP))
            .await
            .unwrap_err();
        assert_error(&err, 400, "invalid_csr");
    }
}

#[tokio::test]
async fn poll_token_only_unlocks_its_own_link() {
    let h = harness();
    let a = create_link(&h).await;
    let b = create_link(&h).await;
    assert_ne!(a.link_id, b.link_id);
    assert_ne!(a.poll_token, b.poll_token);

    let err = h
        .service
        .get_status(&a.link_id, &b.poll_token)
        .await
        .unwrap_err();
    assert_error(&err, 403, "forbidden");
}

#[tokio::test]
async fn unknown_link_is_not_found_on_every_endpoint() {
    let h = harness();
    let err = send_email(&h, "missing", "admin@example.com")
        .await
        .unwrap_err();
    assert_error(&err, 404, "not_found");
    let err = verify(&h, "missing", "admin@example.com", "123456")
        .await
        .unwrap_err();
    assert_error(&err, 404, "not_found");
    let err = h.approve("missing", "token").await.unwrap_err();
    assert_error(&err, 401, "unauthorized");
    let err = h.service.get_status("missing", "token").await.unwrap_err();
    assert_error(&err, 404, "not_found");
    assert!(h.email.sent().is_empty());
}

#[tokio::test]
async fn email_validation_rejects_addresses_that_could_reach_other_recipients() {
    let h = harness();
    let link = create_link(&h).await;
    for email in [
        "",
        "admin",
        "admin@",
        "@example.com",
        "admin@localhost",
        "admin@@example.com",
        "admin@example.com,attacker@example.com",
        "Admin <admin@example.com>",
        "admin@example.com\r\nBcc: attacker@example.com",
        "ad min@example.com",
        ".admin@example.com",
        "admin.@example.com",
        "ad..min@example.com",
        "admin@-example.com",
        "admin@example-.com",
        "admin@example..com",
        "admin@example.com.",
        "admin@exa_mple.com",
        "admïn@example.com",
        "admin\"@example.com",
    ] {
        let err = send_email(&h, &link.link_id, email).await.unwrap_err();
        assert_eq!((err.status, err.code), (400, "invalid_email"), "{email:?}");
    }
    assert!(h.email.sent().is_empty());
    assert_eq!(h.turnstile.calls(), 0);
}

#[tokio::test]
async fn email_length_limits_are_inclusive() {
    let h = harness();
    let link = create_link(&h).await;

    let local_at_limit = format!("{}@example.com", "a".repeat(64));
    send_email(&h, &link.link_id, &local_at_limit)
        .await
        .expect("64 character local part");
    let local_over = format!("{}@example.com", "a".repeat(65));
    let err = send_email(&h, &link.link_id, &local_over)
        .await
        .unwrap_err();
    assert_error(&err, 400, "invalid_email");

    let label_over = format!("admin@{}.com", "a".repeat(64));
    let err = send_email(&h, &link.link_id, &label_over)
        .await
        .unwrap_err();
    assert_error(&err, 400, "invalid_email");
}

#[tokio::test]
async fn code_is_bound_to_the_email_it_was_sent_to() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "alice@example.com").await;

    let err = verify(&h, &link.link_id, "mallory@example.com", &code)
        .await
        .unwrap_err();
    assert_error(&err, 400, "invalid_code");
    assert_eq!(h.store.session_count(), 0);
    assert_eq!(
        h.store.codes()[0].attempts,
        0,
        "guessing for another address must not burn alice's attempts"
    );

    verify(&h, &link.link_id, "alice@example.com", &code)
        .await
        .expect("alice can still verify");
}

#[tokio::test]
async fn code_is_bound_to_the_link_it_was_sent_for() {
    let h = harness();
    let link = create_link(&h).await;
    let other = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;

    let err = verify(&h, &other.link_id, "admin@example.com", &code)
        .await
        .unwrap_err();
    assert_error(&err, 400, "invalid_code");
    assert!(
        h.store
            .link(&other.link_id)
            .unwrap()
            .verified_email
            .is_none()
    );
}

#[tokio::test]
async fn codes_for_different_emails_on_one_link_are_independent() {
    let h = harness();
    let link = create_link(&h).await;
    let alice = send_and_code(&h, &link.link_id, "alice@example.com").await;
    let bob = send_and_code(&h, &link.link_id, "bob@example.com").await;

    verify(&h, &link.link_id, "alice@example.com", &alice)
        .await
        .expect("sending bob a code must not invalidate alice's");
    verify(&h, &link.link_id, "bob@example.com", &bob)
        .await
        .expect("bob's code");
}

#[tokio::test]
async fn code_expires_at_its_ttl() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    h.clock.advance(CODE_TTL_SECONDS - 1);
    verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .expect("one second before expiry");

    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    h.clock.advance(CODE_TTL_SECONDS);
    let err = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .unwrap_err();
    assert_error(&err, 400, "invalid_code");
    assert_eq!(h.store.session_count(), 1);
}

#[tokio::test]
async fn code_with_surrounding_whitespace_is_accepted_but_other_formats_are_not() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;

    for malformed in [
        "",
        "12345",
        "1234567",
        "12 345",
        "١٢٣٤٥٦",
        "+12345",
        "-12345",
    ] {
        let err = verify(&h, &link.link_id, "admin@example.com", malformed)
            .await
            .unwrap_err();
        assert_eq!(
            (err.status, err.code),
            (400, "invalid_code"),
            "{malformed:?}"
        );
    }
    assert_eq!(
        h.store.codes()[0].attempts,
        0,
        "malformed codes are not counted"
    );

    verify(
        &h,
        &link.link_id,
        "admin@example.com",
        &format!(" {code}\n"),
    )
    .await
    .expect("trimmed code");
}

#[tokio::test]
async fn requesting_a_new_code_after_lockout_allows_verification_again() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    for _ in 0..MAX_CODE_ATTEMPTS {
        let _ = verify(&h, &link.link_id, "admin@example.com", wrong_code(&code)).await;
    }
    let err = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .unwrap_err();
    assert_error(&err, 400, "invalid_code");

    let fresh = send_and_code(&h, &link.link_id, "admin@example.com").await;
    verify(&h, &link.link_id, "admin@example.com", &fresh)
        .await
        .expect("new code after lockout");
}

#[tokio::test]
async fn failed_turnstile_does_not_consume_email_quota() {
    let h = harness();
    let link = create_link(&h).await;
    h.turnstile.set_allow(false);
    for _ in 0..EMAIL_LIMIT_PER_LINK_PER_HOUR * 2 {
        let err = h
            .service
            .send_email(
                &link.link_id,
                &SendEmailRequest {
                    email: "admin@example.com".into(),
                    turnstile_token: "forged".into(),
                },
                Some(TEST_IP),
            )
            .await
            .unwrap_err();
        assert_error(&err, 403, "turnstile_failed");
    }

    send_email(&h, &link.link_id, "admin@example.com")
        .await
        .expect("a human can still request a code");
}

#[tokio::test]
async fn email_address_quota_ignores_case() {
    let h = harness();
    let links = [create_link(&h).await, create_link(&h).await];
    for i in 0..EMAIL_LIMIT_PER_ADDRESS_PER_HOUR as usize {
        let email = if i % 2 == 0 {
            "Shared@Example.com"
        } else {
            "shared@example.COM"
        };
        send_email(&h, &links[i % 2].link_id, email)
            .await
            .expect("within address limit");
    }
    let err = send_email(&h, &links[1].link_id, "SHARED@EXAMPLE.COM")
        .await
        .unwrap_err();
    assert_error(&err, 429, "rate_limited");
}

#[tokio::test]
async fn email_quota_per_ip_spans_links_and_addresses() {
    let h = harness();
    let per_link = EMAIL_LIMIT_PER_LINK_PER_HOUR;
    let links_needed = EMAIL_LIMIT_PER_IP_PER_HOUR.div_ceil(per_link) + 1;
    let mut links = Vec::new();
    for i in 0..links_needed {
        let ip = format!("198.51.100.{i}");
        links.push(
            h.create_link_from(&create_request(), Some(&ip))
                .await
                .unwrap(),
        );
    }

    for i in 0..EMAIL_LIMIT_PER_IP_PER_HOUR {
        let link = &links[(i / per_link) as usize];
        h.send_email_from(&link.link_id, &format!("user{i}@example.com"), TEST_IP)
            .await
            .expect("within ip limit");
    }
    let unused = links.last().unwrap();
    let err = h
        .send_email_from(&unused.link_id, "fresh@example.com", TEST_IP)
        .await
        .unwrap_err();
    assert_error(&err, 429, "rate_limited");

    h.send_email_from(&unused.link_id, "fresh2@example.com", "198.51.100.200")
        .await
        .expect("another ip is unaffected");
}

#[tokio::test]
async fn rate_limits_reset_after_the_window() {
    let h = harness();
    for _ in 0..CREATE_LIMIT_PER_HOUR {
        create_link(&h).await;
    }
    let err = h
        .create_link_from(&create_request(), Some(TEST_IP))
        .await
        .unwrap_err();
    assert_error(&err, 429, "rate_limited");

    h.clock.advance(RATE_LIMIT_WINDOW_SECONDS);
    h.create_link_from(&create_request(), Some(TEST_IP))
        .await
        .expect("allowed in the next window");
}

#[tokio::test]
async fn create_quota_treats_ip_case_and_whitespace_as_the_same_client() {
    let h = harness();
    for i in 0..CREATE_LIMIT_PER_HOUR {
        let ip = if i % 2 == 0 {
            "2001:DB8::1"
        } else {
            " 2001:db8::1 "
        };
        h.create_link_from(&create_request(), Some(ip))
            .await
            .unwrap();
    }
    let err = h
        .create_link_from(&create_request(), Some("2001:db8::1"))
        .await
        .unwrap_err();
    assert_error(&err, 429, "rate_limited");
}

#[tokio::test]
async fn signed_link_rejects_further_emails_and_codes() {
    let h = harness();
    let link = create_link(&h).await;
    let code = send_and_code(&h, &link.link_id, "other@example.com").await;
    let session = h.verified_session(&link.link_id, "admin@example.com").await;
    h.approve(&link.link_id, &session).await.unwrap();

    let err = send_email(&h, &link.link_id, "admin@example.com")
        .await
        .unwrap_err();
    assert_error(&err, 409, "link_not_pending");
    let err = verify(&h, &link.link_id, "other@example.com", &code)
        .await
        .unwrap_err();
    assert_error(&err, 409, "link_not_pending");
    assert_eq!(
        h.store
            .link(&link.link_id)
            .unwrap()
            .verified_email
            .as_deref(),
        Some("admin@example.com")
    );
}

#[tokio::test]
async fn signed_link_stays_signed_and_pollable_after_its_ttl() {
    let h = harness();
    let link = h.signed_link().await;
    h.clock.advance(LINK_TTL_SECONDS * 2);

    let status = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .unwrap();
    assert_eq!(status.state.as_str(), LinkState::Signed.as_str());
    assert!(status.plist.is_some());
    assert_eq!(
        h.store.link(&link.link_id).unwrap().state,
        LinkState::Signed
    );
}

#[tokio::test]
async fn link_expires_exactly_at_its_ttl() {
    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS - 1);
    send_email(&h, &link.link_id, "admin@example.com")
        .await
        .expect("one second before expiry");

    h.clock.advance(1);
    let err = send_email(&h, &link.link_id, "admin@example.com")
        .await
        .unwrap_err();
    assert_error(&err, 410, "link_expired");
}

#[tokio::test]
async fn expired_link_cannot_be_verified_even_with_a_live_code() {
    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS - 60);
    let code = send_and_code(&h, &link.link_id, "admin@example.com").await;
    h.clock.advance(60);

    let err = verify(&h, &link.link_id, "admin@example.com", &code)
        .await
        .unwrap_err();
    assert_error(&err, 410, "link_expired");
    assert_eq!(h.store.session_count(), 0);
}

#[tokio::test]
async fn link_marked_expired_by_polling_refuses_a_live_session() {
    let h = harness();
    let link = create_link(&h).await;
    h.clock.advance(LINK_TTL_SECONDS - 60);
    let session = h.verified_session(&link.link_id, "admin@example.com").await;
    h.clock.advance(60);
    let status = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .unwrap();
    assert_eq!(status.state.as_str(), LinkState::Expired.as_str());

    let err = h.approve(&link.link_id, &session).await.unwrap_err();
    assert_error(&err, 410, "link_expired");
    assert_eq!(h.signer.calls(), 0);
}

#[tokio::test]
async fn session_is_valid_until_its_ttl() {
    let h = harness();
    let link = create_link(&h).await;
    let session = h.verified_session(&link.link_id, "admin@example.com").await;
    h.clock.advance(SESSION_TTL_SECONDS - 1);
    h.approve(&link.link_id, &session)
        .await
        .expect("one second before session expiry");
}

#[tokio::test]
async fn session_token_must_match_exactly_apart_from_surrounding_whitespace() {
    let h = harness();
    let link = create_link(&h).await;
    let session = h.verified_session(&link.link_id, "admin@example.com").await;

    for token in [
        session.to_uppercase(),
        session[..session.len() - 1].to_string(),
        format!("{session}x"),
        "   ".to_string(),
    ] {
        let err = h.approve(&link.link_id, &token).await.unwrap_err();
        assert_error(&err, 401, "unauthorized");
    }
    assert_eq!(h.signer.calls(), 0);

    h.approve(&link.link_id, &format!(" {session} "))
        .await
        .expect("whitespace is trimmed");
}

#[tokio::test]
async fn poll_token_and_session_token_are_not_interchangeable() {
    let h = harness();
    let link = create_link(&h).await;
    let session = h.verified_session(&link.link_id, "admin@example.com").await;

    let err = h
        .approve(&link.link_id, &link.poll_token)
        .await
        .unwrap_err();
    assert_error(&err, 401, "unauthorized");
    let err = h
        .service
        .get_status(&link.link_id, &session)
        .await
        .unwrap_err();
    assert_error(&err, 403, "forbidden");
}

#[tokio::test]
async fn approve_records_the_approving_sessions_email() {
    let h = harness();
    let link = create_link(&h).await;
    let alice = h.verified_session(&link.link_id, "alice@example.com").await;
    let _bob = h.verified_session(&link.link_id, "bob@example.com").await;

    h.approve(&link.link_id, &alice).await.unwrap();
    let status = h
        .service
        .get_status(&link.link_id, &link.poll_token)
        .await
        .unwrap();
    assert_eq!(status.verified_email.as_deref(), Some("alice@example.com"));
}

#[tokio::test]
async fn approve_can_be_retried_after_a_signing_failure() {
    let h = harness();
    let link = create_link(&h).await;
    let session = h.verified_session(&link.link_id, "admin@example.com").await;

    h.signer.set_fail(true);
    let err = h.approve(&link.link_id, &session).await.unwrap_err();
    assert_error(&err, 502, "signing_failed");
    assert!(h.store.link(&link.link_id).unwrap().plist.is_none());

    h.signer.set_fail(false);
    let approved = h.approve(&link.link_id, &session).await.unwrap();
    assert_eq!(approved.state.as_str(), LinkState::Signed.as_str());
    assert!(h.store.link(&link.link_id).unwrap().plist.is_some());
}

#[tokio::test]
async fn verification_url_uses_the_configured_public_url() {
    let h = harness();
    for (public_url, expected_prefix) in [
        ("", "https://services.mattrax.app/link/"),
        ("   ", "https://services.mattrax.app/link/"),
        (" https://svc.example// ", "https://svc.example/link/"),
    ] {
        let service = ApnsService::new(
            h.store.clone(),
            h.clock.clone(),
            h.email.clone(),
            h.turnstile.clone(),
            TestSigner::new(),
            public_url,
        );
        let link = service
            .create_link(&create_request(), Some("192.0.2.50"))
            .await
            .unwrap();
        assert_eq!(
            link.verification_url,
            format!("{expected_prefix}{}", link.link_id),
            "{public_url:?}"
        );
    }
}
