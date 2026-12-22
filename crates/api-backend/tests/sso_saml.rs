#![allow(clippy::unwrap_used)]

mod common;

use std::time::{Duration, SystemTime};

use base64::Engine as _;
use http::StatusCode;
use mttx_api::Registration;
use mttx_config_schema::{
    ConfigAccount, ResolvedConfig, SamlConfig, SsoConfig, SsoProtocol, SsoProvider, TenantConfig,
    Text,
};
use mttx_domain::{Email, SessionId, SessionPrincipal, TenantId};
use saml::{
    Attribute, AuthnContextClassRef, Binding, C14nAlgorithm, ConsumeAuthnRequest, Endpoint,
    IdentityProvider, IdentityProviderConfig, IdpAssertionSigning, IdpLogoutSigning,
    IdpLogoutWantSigned, IssueResponse, KeyPair, NameId, NameIdFormat, PeerCryptoPolicy,
    ServiceProvider, ServiceProviderConfig, SpDescriptor, SpLogoutSigning, SpLogoutWantSigned,
    SpWantSigned, SsoResponseDispatch, SsoResponseEndpoint, WireDirection, X509Certificate,
    decode_wire,
};
use url::Url;

use common::*;

const IDP_ENTITY_ID: &str = "https://idp.example.test/saml";
const IDP_SSO_URL: &str = "https://idp.example.test/sso";

const IDP_CERT_PEM: &[u8] = b"-----BEGIN CERTIFICATE-----
MIIDCzCCAfOgAwIBAgIUMOn0qquTgAJJwHbKm2N1V464CDIwDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJc2FtbC10ZXN0MCAXDTI2MDUyNjIxMzcwMVoYDzIxMjYw
NTAyMjEzNzAxWjAUMRIwEAYDVQQDDAlzYW1sLXRlc3QwggEiMA0GCSqGSIb3DQEB
AQUAA4IBDwAwggEKAoIBAQDaqL2wBXPWOtBqKErO58ddEa8L9r7OlI1Gh+SseXo1
ZYYH/cISplLMqch8SWk0rH4Aeg1/dcGYATVHYisToko785FphNiAVN3Mz4sL99lU
G7kogP88Beoe0N0s5o8Q53OXD2mHiLwkds0SoH5p8ghlM+Spw1gSq70+MJGKnaBS
O1XocupxARVb1MYhGnDDbJYAip2P2/eg0M7TPi4Kwe6yRndRbcTzKltTOECKaUBU
RbdE6fkwegMNOZ7vivQYsNUkrrgDYjEIKh8bmSsI61vNNhYJpdgja0UHnfguKinX
vF0GlFdtAWn9N8i+d7BfHyaj4TWjqRL8xM5ThM7Cts7BAgMBAAGjUzBRMB0GA1Ud
DgQWBBSyw8b031HFXwOSpE0SzavfT1RHxjAfBgNVHSMEGDAWgBSyw8b031HFXwOS
pE0SzavfT1RHxjAPBgNVHRMBAf8EBTADAQH/MA0GCSqGSIb3DQEBCwUAA4IBAQDG
Tn/w5sMK7ceNJa1jAwJKdhumlwknBP3ifozKX3ikmdU+yAs4W1iiGXtaZaL9tv6/
Pg9YXJBJaEO5tyH/xwEjH7+QDqrCIZ77ljZk0Qf0Rl3jdUnnR6TGF4+ToKtN+uG0
gZwXRBtjo+B/hL5mxP72/AHqvowVGblTzuefruuEUs/2bOD11XjW7wKl7kzYLZ65
kj8IXjzTetBlAqqhmQrEmIwVAtcURS+lfLvl7QZVvRwuKadvIa63kJSybV51oahN
08amDJRd0NXHBYHpPlCCUwujcTw2aBGzRgR+Pkx/kJSTOcx4+QZiYBB3BCvYhzg5
UkTEs4+5J1kgDIklDumS
-----END CERTIFICATE-----
";

const IDP_KEY_PEM: &[u8] = b"-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDaqL2wBXPWOtBq
KErO58ddEa8L9r7OlI1Gh+SseXo1ZYYH/cISplLMqch8SWk0rH4Aeg1/dcGYATVH
YisToko785FphNiAVN3Mz4sL99lUG7kogP88Beoe0N0s5o8Q53OXD2mHiLwkds0S
oH5p8ghlM+Spw1gSq70+MJGKnaBSO1XocupxARVb1MYhGnDDbJYAip2P2/eg0M7T
Pi4Kwe6yRndRbcTzKltTOECKaUBURbdE6fkwegMNOZ7vivQYsNUkrrgDYjEIKh8b
mSsI61vNNhYJpdgja0UHnfguKinXvF0GlFdtAWn9N8i+d7BfHyaj4TWjqRL8xM5T
hM7Cts7BAgMBAAECggEABncvn7czjwm/bKorFx3lqF/73PbTesyL9mJRjdOMPGy3
d0BGxzIll+Fr2Rf7HUh989HoGQUgf7gGbSlPFIYrm4T232fDFp1bzyDyb7zJD3p/
4b2Zvnq+yuE6bwfUwmdTpMt6/3vYs1vTccnu3v9eBe8QQ4BQGAI9xutc/Fwvl8rV
FZ+/Ze07Mbbxk9f+PROFI/xCopwup1/rMBuN5CEgaL1uZmZPl9snVADjMkn2TluV
XeS01xq7ahpJxjr/tIl5XgFC/214DpLLUxgxGPvKnvPOaUsSwnWZ0S2Se8VJsa7p
i/jM4R/VXa5j52kIDOf8gojg+7BxoRxCqxTzSJl9CQKBgQD/cO2rbHA/bj81xebh
Th5DzJHFdDQJEjPqg8E2jBKrUKli0LsH0WmtNozVjv2RrB4VU5dJmGINJu26i5p/
rbkhtoCfZqoCyWnz1pbHPHoe2OSQhIUv2Srd/VhbvqNTjAMdebnFH+s/ewrxlh9S
kpY8leANhIRJfYzkHylkHocNSQKBgQDbIzYMFd7oywEj3IE+LCLQXHEbwxrPfR23
rC0gfR0RseupxNosMTnHNRjF7bXg+qKO6AQ8MZaYgfyUjELDgpLrKhBOc84HgAvD
HuUz3xVlWIdOQS3LcReHjN7tyFjR+SUYywuRiPNskyZOfWlt8LnvjPy2Xx/bcHht
Vooqe2WNuQKBgBUmEmdo+PondJBNLEpnH1ZZr4/7iPtfSHEYK30Kp9kLOpr10SZa
jjdLFunvhsryxyLY4uOy/Bs+p9wUBtyfU36ZD5ki9Nx6NI19rMoeFbZMGtBkSGqn
vkbW3OPrqrYWF4PvOhQ6Ck4dL9DErx81B79IYV59JD65aFrSwaiKZoARAoGBANmE
DfXZD7ZLKwqJqdAoxzXDTJKeC1LBgmn6gaCqD9ysmpudRmJvSkauMbTly49RuWHY
c7u8DRu8ixZ4Uxz10xeSXTVCRdO0CfjYBfKDER3TzhqjH+28h/qIng+wullR0LzX
btg69EVlmrR2T9xNAoMBkycDLQAIl8EQEX0xlxAhAoGAWNKS/mkM7OTHp1sOzcZ+
3qNoH4s30zdYQAmSwdgZDe+LcCnvZn8IsxsR5aaJYbYFeziAeB+PVMfTdcW89/Qn
72b0KDgBZ9FpLMzYg86nuAZ0moDgg2hY49e+XD6VYVwiPWO5VL4CE+HGyfOsqgDx
K0dYsJzrrDnL23ajO1yzAak=
-----END PRIVATE KEY-----
";

fn test_idp() -> IdentityProvider {
    let key = KeyPair::from_pkcs8_pem(IDP_KEY_PEM).expect("idp private key");
    let cert = X509Certificate::from_pem(IDP_CERT_PEM).expect("idp certificate");
    let signing_key = key.with_certificate(cert).expect("attach certificate");
    IdentityProvider::new(IdentityProviderConfig {
        entity_id: IDP_ENTITY_ID.to_owned(),
        sso: vec![
            Endpoint::post(IDP_SSO_URL, 0, true),
            Endpoint::redirect(IDP_SSO_URL, 1, false),
        ],
        slo: vec![],
        artifact_resolution: vec![],
        supported_name_id_formats: vec![NameIdFormat::Persistent, NameIdFormat::EmailAddress],
        default_name_id_format: NameIdFormat::EmailAddress,
        signing_key,
        decryption_key: None,
        want_authn_requests_signed: false,
        assertion_signing: IdpAssertionSigning {
            sign_responses: false,
            sign_assertions: true,
        },
        encrypt_assertions_when_possible: false,
        logout_signing: IdpLogoutSigning::default(),
        logout_want_signed: IdpLogoutWantSigned::default(),
        default_session_duration: Duration::from_hours(1),
        max_authn_request_age: IdentityProviderConfig::DEFAULT_MAX_AUTHN_REQUEST_AGE,
        default_peer_crypto_policy: PeerCryptoPolicy::strong_defaults(),
        verifier: None,
        outbound_signature_algorithm: saml::SignatureAlgorithm::RsaSha256,
        outbound_digest_algorithm: saml::DigestAlgorithm::Sha256,
        outbound_c14n: C14nAlgorithm::ExclusiveCanonical,
        outbound_data_encryption_algorithm: saml::DataEncryptionAlgorithm::Aes256Gcm,
        outbound_key_transport_algorithm: saml::KeyTransportAlgorithm::RsaOaep,
    })
    .expect("idp")
}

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
    idp: IdentityProvider,
}

async fn saml_setup() -> SamlSetup {
    let app = setup(
        Registration::Disabled,
        None,
        false,
        mttx_domain::Timestamp::now(),
    )
    .await;
    let tenant = TenantId::generate();
    let idp = test_idp();
    let metadata = idp.metadata_xml(false).expect("metadata");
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
    let raw_query = url.query().expect("redirect query");
    let decoded = decode_wire(
        raw_query.as_bytes(),
        Binding::HttpRedirect,
        WireDirection::Request,
    )
    .expect("decode SAMLRequest");
    let sp = test_sp_descriptor(&setup.provider_key);
    let parsed = setup
        .idp
        .consume_authn_request(ConsumeAuthnRequest {
            sp: &sp,
            peer_crypto_policy: None,
            max_authn_request_age: None,
            saml_request: &decoded.xml,
            binding: Binding::HttpRedirect,
            relay_state: decoded.relay_state.as_deref(),
            detached_signature: decoded.as_detached_signature(),
            expected_destination: IDP_SSO_URL,
            now: SystemTime::now(),
            clock_skew: Duration::from_secs(60),
        })
        .expect("idp consume authn request");
    let now = SystemTime::now();
    let dispatch = setup
        .idp
        .issue_response(IssueResponse {
            sp: &sp,
            in_response_to: &parsed,
            name_id: NameId::email(email),
            attributes: vec![Attribute::email(email)],
            authn_instant: now,
            session_index: format!("sess-{}", ulid::Ulid::generate()),
            session_not_on_or_after: now.checked_add(Duration::from_hours(1)),
            authn_context_class_ref: AuthnContextClassRef::PasswordProtectedTransport,
            force_encrypt_assertion: Some(false),
            now,
            assertion_lifetime: Duration::from_mins(10),
            subject_confirmation_lifetime: Duration::from_mins(5),
            holder_of_key_cert: None,
        })
        .expect("idp issue response");
    match dispatch {
        SsoResponseDispatch::Post(form) => IssuedForm {
            cookie,
            action: form.action.to_string(),
            response: form.saml_response,
            relay_state: form.relay_state.expect("relay state"),
        },
        SsoResponseDispatch::Artifact(_) => panic!("unexpected artifact dispatch"),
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
