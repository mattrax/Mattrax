#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

mod common;

use base64::Engine as _;
use http::StatusCode;
use mttx_api::Registration;
use mttx_config_schema::{
    ConfigAccount, ResolvedConfig, SamlConfig, SsoConfig, SsoProtocol, SsoProvider, TenantConfig,
    Text,
};
use mttx_domain::{Email, SessionId, SessionPrincipal, TenantId};
use mttx_testkit::SamlIdp;
use saml::{
    NameIdFormat, PeerCryptoPolicy, ServiceProvider, ServiceProviderConfig, SpDescriptor,
    SpLogoutSigning, SpLogoutWantSigned, SpWantSigned, SsoResponseEndpoint,
};
use url::Url;

use common::*;

fn test_sp_descriptor(key: &str) -> SpDescriptor {
    let base = "http://mattrax.test";
    let sp = ServiceProvider::new(ServiceProviderConfig {
        entity_id: format!("{base}/auth/sso/{key}"),
        acs: vec![SsoResponseEndpoint::post(
            format!("{base}/auth/sso/{key}/acs"),
            0,
            true,
        )],
        slo: vec![],
        name_id_formats: vec![NameIdFormat::EmailAddress],
        signing_key: None,
        decryption_key: None,
        sign_authn_requests: false,
        want_signed: SpWantSigned {
            response: false,
            assertions: true,
        },
        allow_unsolicited: true,
        logout_signing: SpLogoutSigning {
            sign_requests: false,
            sign_responses: false,
        },
        logout_want_signed: SpLogoutWantSigned {
            requests: false,
            responses: false,
        },
        default_peer_crypto_policy: PeerCryptoPolicy::strong_defaults(),
        verifier: None,
        outbound_signature_algorithm: saml::SignatureAlgorithm::RsaSha256,
        outbound_digest_algorithm: saml::DigestAlgorithm::Sha256,
    })
    .expect("sp");
    let xml = sp.metadata_xml(false).expect("sp metadata");
    SpDescriptor::from_metadata_xml(xml.as_bytes()).expect("sp descriptor")
}

struct SamlSetup {
    app: TestApp,
    tenant: TenantId,
    provider_key: String,
    idp: SamlIdp,
}

async fn saml_setup() -> SamlSetup {
    let app = setup(Registration::Disabled, None, false, mttx_testkit::now()).await;
    let tenant = mttx_testkit::new_id::<TenantId>();
    let idp = SamlIdp::start();
    let metadata = idp.metadata_xml();
    let provider_key = format!("{tenant}~acme-saml");
    let config = ResolvedConfig {
        tenant: TenantConfig {
            id: Some(tenant.clone()),
            server: Some("http://mattrax.test".to_owned()),
            name: "Acme".to_owned(),
            icon: None,
            domain: Some(Text::Plain("acme.example".to_owned())),
            support: None,
            ci: None,
            android: None,
            sso: Some(SsoConfig {
                providers: vec![
                    SsoProvider {
                        id: "acme-saml".to_owned(),
                        name: Some(Text::Plain("Acme SSO".to_owned())),
                        protocol: SsoProtocol::Saml,
                        allowed_domains: vec!["acme.example".to_owned()],
                        saml: Some(SamlConfig {
                            metadata: Some(Text::Plain(metadata)),
                            metadata_url: None,
                            issuer: None,
                            sso_url: None,
                            certificate: None,
                            email_attribute: Some("email".to_owned()),
                            name_attribute: None,
                        }),
                        oidc: None,
                    },
                    SsoProvider {
                        id: "broken".to_owned(),
                        name: None,
                        protocol: SsoProtocol::Saml,
                        allowed_domains: vec!["broken.example".to_owned()],
                        saml: Some(SamlConfig {
                            metadata: None,
                            metadata_url: None,
                            issuer: None,
                            sso_url: None,
                            certificate: None,
                            email_attribute: None,
                            name_attribute: None,
                        }),
                        oidc: None,
                    },
                ],
            }),
            apple: None,
        },
        accounts: vec![ConfigAccount {
            name: Some(Text::Plain("Owner".to_owned())),
            email: Text::Plain("owner@acme.example".to_owned()),
        }],
        policies: Vec::new(),
    };
    let owner = Email::parse("owner@acme.example").unwrap();
    create_tenant_with_config(&app, &tenant, "Acme", &owner, &config).await;
    SamlSetup {
        app,
        tenant,
        provider_key,
        idp,
    }
}

struct IssuedForm {
    response: String,
    relay_state: String,
    action: String,
    cookie: String,
}

async fn begin_login(setup: &SamlSetup, start_query: &str, email: &str) -> IssuedForm {
    let start_path = format!(
        "/auth/sso/{}/start{}",
        setup.provider_key,
        if start_query.is_empty() {
            String::new()
        } else {
            format!("?{start_query}")
        }
    );
    let (status, headers, body) = get(&setup.app, &start_path).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    let cookie = set_cookie_pair(&headers, "mttx_sso").expect("browser binding cookie");
    let location = header(&headers, "location").expect("sso redirect location");
    let url = Url::parse(location).expect("redirect url");
    assert_eq!(
        url.origin().ascii_serialization(),
        "https://idp.example.test"
    );
    let sp = test_sp_descriptor(&setup.provider_key);
    let post = setup.idp.answer(&sp, &url, email);
    IssuedForm {
        cookie,
        action: post.action,
        response: post.response,
        relay_state: post.relay_state,
    }
}

async fn post_saml_response(
    app: &TestApp,
    provider_key: &str,
    form: &IssuedForm,
) -> (StatusCode, http::HeaderMap, String) {
    post_saml_response_with_cookie(app, provider_key, form, &form.cookie).await
}

async fn post_saml_response_with_cookie(
    app: &TestApp,
    provider_key: &str,
    form: &IssuedForm,
    cookie: &str,
) -> (StatusCode, http::HeaderMap, String) {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("SAMLResponse", &form.response)
        .append_pair("RelayState", &form.relay_state)
        .finish();
    send(
        app,
        "POST",
        &format!("/auth/sso/{provider_key}/acs"),
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("cookie", cookie),
        ],
        Some(body),
    )
    .await
}

#[tokio::test]
async fn saml_discovery_account_sign_in_and_replay_rejection() {
    let setup = saml_setup().await;

    let (status, _, body) = get(&setup.app, "/auth/sso/providers?email=owner%40acme.example").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let providers = json(&body);
    let items = providers["providers"].as_array().expect("providers");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["key"], setup.provider_key);
    assert_eq!(items[0]["id"], "acme-saml");
    assert_eq!(items[0]["name"], "Acme SSO");
    assert_eq!(items[0]["protocol"], "saml");
    let (status, _, body) = get(
        &setup.app,
        "/auth/sso/providers?email=someone%40other.example",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(json(&body)["providers"].as_array().unwrap().is_empty());

    let form = begin_login(&setup, "next=%2Fdashboard", "owner@acme.example").await;
    assert_eq!(
        form.action,
        format!("http://mattrax.test/auth/sso/{}/acs", setup.provider_key)
    );
    let (status, headers, body) = post_saml_response(&setup.app, &setup.provider_key, &form).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    assert_eq!(header(&headers, "location"), Some("/dashboard"));
    let session_pair = set_cookie_pair(&headers, "mttx_session").expect("session cookie");
    let session_id = SessionId::parse(cookie_value(&session_pair)).expect("session id");
    let session = setup
        .app
        .state
        .depot
        .session_get(&session_id)
        .await
        .expect("session get")
        .expect("session row");
    assert_eq!(session.email, Email::parse("owner@acme.example").unwrap());
    assert_eq!(session.principal, SessionPrincipal::Account);
    assert_eq!(session.idp.as_deref(), Some(setup.provider_key.as_str()));

    let (status, _, body) = get_headers(
        &setup.app,
        "/auth/session",
        &[("cookie", session_pair.as_str())],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["account"]["email"], "owner@acme.example");

    let (status, _, body) = post_saml_response(&setup.app, &setup.provider_key, &form).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("replay"), "{body}");
}

#[tokio::test]
async fn saml_rejects_tampered_wrong_domain_provider_and_expired_state() {
    let setup = saml_setup().await;

    let tampered = begin_login(&setup, "", "owner@acme.example").await;
    let mut response_xml = base64::engine::general_purpose::STANDARD
        .decode(&tampered.response)
        .expect("decode saml response");
    let needle = b"owner@acme.example";
    let position = response_xml
        .windows(needle.len())
        .position(|window| window == needle)
        .expect("email in assertion");
    response_xml[position] = b'O';
    let tampered = IssuedForm {
        response: base64::engine::general_purpose::STANDARD.encode(&response_xml),
        ..tampered
    };
    let (status, _, body) = post_saml_response(&setup.app, &setup.provider_key, &tampered).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.to_ascii_lowercase().contains("signature"), "{body}");

    let wrong_domain = begin_login(&setup, "", "outsider@evil.example").await;
    let (status, _, body) =
        post_saml_response(&setup.app, &setup.provider_key, &wrong_domain).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("not allowed"), "{body}");

    let wrong_provider = begin_login(&setup, "", "owner@acme.example").await;
    let (status, _, body) = post_saml_response(
        &setup.app,
        &format!("{}~other", setup.tenant),
        &wrong_provider,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("does not match provider"), "{body}");

    let expiring = begin_login(&setup, "", "owner@acme.example").await;
    setup.app.clock.advance_seconds(601);
    let (status, _, body) = post_saml_response(&setup.app, &setup.provider_key, &expiring).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("invalid or expired SSO state"), "{body}");
}

#[tokio::test]
async fn saml_user_principal_and_enrollment_redirect() {
    let setup = saml_setup().await;
    let form = begin_login(
        &setup,
        "enrollment=enr_12345678901234567890123456",
        "user@acme.example",
    )
    .await;
    let (status, headers, body) = post_saml_response(&setup.app, &setup.provider_key, &form).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    assert_eq!(
        header(&headers, "location"),
        Some("/enroll/enr_12345678901234567890123456")
    );
    let session_pair = set_cookie_pair(&headers, "mttx_session").expect("session cookie");
    let session_id = SessionId::parse(cookie_value(&session_pair)).expect("session id");
    let session = setup
        .app
        .state
        .depot
        .session_get(&session_id)
        .await
        .unwrap()
        .expect("session row");
    assert_eq!(session.email, Email::parse("user@acme.example").unwrap());
    assert_eq!(session.principal, SessionPrincipal::User);
    assert_eq!(session.idp.as_deref(), Some(setup.provider_key.as_str()));

    let (status, _, body) = get_headers(
        &setup.app,
        "/auth/session",
        &[("cookie", session_pair.as_str())],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["account"], serde_json::Value::Null);
}

#[tokio::test]
async fn saml_response_must_come_from_the_browser_that_started_sign_in() {
    let setup = saml_setup().await;
    let (_, headers, _) = get(
        &setup.app,
        &format!("/auth/sso/{}/start", setup.provider_key),
    )
    .await;
    let binding = headers
        .get_all(http::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("mttx_sso="))
        .expect("browser binding cookie");
    for attribute in ["HttpOnly", "Secure", "SameSite=None", "Path=/auth/sso/"] {
        assert!(binding.contains(attribute), "{binding}");
    }

    let victim = begin_login(&setup, "", "owner@acme.example").await;
    let attacker = begin_login(&setup, "", "owner@acme.example").await;
    for cookie in ["", victim.cookie.as_str()] {
        let (status, headers, body) =
            post_saml_response_with_cookie(&setup.app, &setup.provider_key, &attacker, cookie)
                .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("started in a different browser"), "{body}");
        assert!(set_cookie_pair(&headers, "mttx_session").is_none());
    }

    let (status, headers, body) =
        post_saml_response(&setup.app, &setup.provider_key, &attacker).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    assert!(set_cookie_pair(&headers, "mttx_session").is_some());
}

#[tokio::test]
async fn saml_start_reports_missing_configuration_and_invalid_relay_state() {
    let setup = saml_setup().await;
    let (status, _, body) = get(&setup.app, "/auth/sso/env~saml/start").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("Sign-in failed"));
    let (status, _, body) = get(
        &setup.app,
        &format!("/auth/sso/{}~broken/start", setup.tenant),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("needs metadata"), "{body}");

    let (status, _, body) = send(
        &setup.app,
        "POST",
        &format!("/auth/sso/{}/acs", setup.provider_key),
        &[("content-type", "application/x-www-form-urlencoded")],
        Some("SAMLResponse=abc".to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("missing SAML RelayState"));

    let (status, _, body) = send(
        &setup.app,
        "POST",
        &format!("/auth/sso/{}/acs", setup.provider_key),
        &[("content-type", "application/x-www-form-urlencoded")],
        Some("SAMLResponse=abc&RelayState=not-a-token".to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("invalid or expired SSO state"));
}
