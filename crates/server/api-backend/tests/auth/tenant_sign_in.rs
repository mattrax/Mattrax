#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use http::StatusCode;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::audit::{AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, Outcome};
use mttx_domain::{Email, TenantId};
use mttx_testkit::{
    OidcIssuer, PUBLIC_URL, SamlIdp, TestResponse, TestResponseExt, TestServer, unique_email,
};
use saml::SpDescriptor;
use serde_json::{Value, json};

const SIGNIN_COOKIE: &str = "__Host-mattrax_signin";
const SESSION_COOKIE: &str = "__Host-mattrax_session";
const ACS: &str = "/auth/sso/acs";
const OIDC_PROVIDER: &str = "acme-oidc";
const SAML_PROVIDER: &str = "acme-saml";
const CLIENT_ID: &str = "acme-app";

fn config(tenant: &TenantId, owner: &Email, providers: Value, grants: Value) -> ResolvedConfig {
    let mut access =
        vec![json!({ "provider": "mattrax", "email": owner.as_str(), "role": "administrator" })];
    access.extend(grants.as_array().cloned().unwrap_or_default());
    serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "providers": providers,
            "roles": { "helpdesk": ["devices:read"] },
            "access": access,
        },
    }))
    .expect("configuration")
}

async fn events(server: &TestServer, tenant: &TenantId, kind: AuditKind) -> Vec<AuditEvent> {
    server
        .depot()
        .audit_list(tenant, &AuditFilter::All, None, 500)
        .await
        .expect("audit list")
        .items
        .into_iter()
        .filter(|event| event.data.kind() == kind)
        .collect()
}

fn subject(event: &AuditEvent) -> &str {
    match &event.actor {
        AuditActor::Identity { subject, .. } => subject,
        AuditActor::Device { .. } | AuditActor::System { .. } => "",
    }
}

async fn start(server: &TestServer, provider: &str, tenant: &TenantId) -> TestResponse {
    server
        .post("/internal/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": provider, "tenant": tenant, "return_to": "/" }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER)
}

async fn oidc_sign_in(
    server: &TestServer,
    fake: &OidcIssuer,
    tenant: &TenantId,
    email: &Email,
) -> TestResponse {
    let started = start(server, OIDC_PROVIDER, tenant).await;
    let binding = started.cookie(SIGNIN_COOKIE).expect("binding cookie");
    let nonce = started.location_param("nonce");
    let state = started.location_param("state");
    fake.set_claims(json!({ "aud": CLIENT_ID, "sub": email.as_str(), "name": "Person" }));
    fake.set_identity(Some(&nonce), email.as_str(), true);
    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
}

async fn tenant_with_oidc(server: &TestServer, fake: &OidcIssuer) -> (TenantId, Email, Email) {
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let providers = json!([{
        "id": OIDC_PROVIDER,
        "name": "Acme OIDC",
        "oidc": { "issuer": fake.issuer(), "client_id": CLIENT_ID },
    }]);
    let grants =
        json!([{ "provider": OIDC_PROVIDER, "email": alice.as_str(), "role": "helpdesk" }]);
    server
        .activate_config(
            &tenant.id,
            &config(&tenant.id, &tenant.owner, providers, grants),
        )
        .await;
    (tenant.id, tenant.owner, alice)
}

#[tokio::test]
async fn a_tenant_oidc_sign_in_is_recorded_in_the_tenant() {
    let fake = OidcIssuer::start().await;
    let server = TestServer::builder()
        .local_identity_providers()
        .build()
        .await;
    let (tenant, _, alice) = tenant_with_oidc(&server, &fake).await;

    let finished = oidc_sign_in(&server, &fake, &tenant, &alice)
        .await
        .assert_status(StatusCode::SEE_OTHER);
    assert!(finished.cookie(SESSION_COOKIE).is_some());

    let signed_in = events(&server, &tenant, AuditKind::AuthSignedIn).await;
    assert_eq!(signed_in.len(), 1);
    assert_eq!(subject(&signed_in[0]), alice.as_str());
    assert!(matches!(signed_in[0].outcome, Outcome::Success));
    assert!(matches!(
        &signed_in[0].data,
        AuditData::AuthSignedIn { provider } if provider == OIDC_PROVIDER
    ));
    assert!(
        events(&server, &tenant, AuditKind::AuthSignInFailed)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_tenant_oidc_identity_the_tenant_refuses_is_recorded_as_a_failed_sign_in() {
    let fake = OidcIssuer::start().await;
    let server = TestServer::builder()
        .local_identity_providers()
        .build()
        .await;
    let (tenant, _, _) = tenant_with_oidc(&server, &fake).await;
    let mallory = unique_email("mallory");

    oidc_sign_in(&server, &fake, &tenant, &mallory)
        .await
        .assert_error(StatusCode::FORBIDDEN, "not-granted");

    let failed = events(&server, &tenant, AuditKind::AuthSignInFailed).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(subject(&failed[0]), mallory.as_str());
    assert!(matches!(failed[0].outcome, Outcome::Denied { .. }));
    assert!(matches!(
        &failed[0].data,
        AuditData::AuthSignInFailed { provider, .. } if provider == OIDC_PROVIDER
    ));
    assert!(
        events(&server, &tenant, AuditKind::AuthSignedIn)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn sign_in_options_are_found_from_a_verified_email_domain() {
    let fake = OidcIssuer::start().await;
    let server = TestServer::builder()
        .local_identity_providers()
        .trusted_domains(&["acme.example"])
        .build()
        .await;
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let providers = json!([{
        "id": OIDC_PROVIDER,
        "name": "Acme OIDC",
        "oidc": { "issuer": fake.issuer(), "client_id": CLIENT_ID },
    }]);
    let grants =
        json!([{ "provider": OIDC_PROVIDER, "email": alice.as_str(), "role": "helpdesk" }]);
    let mut configuration =
        serde_json::to_value(config(&tenant.id, &tenant.owner, providers, grants)).unwrap();
    configuration["tenant"]["domain"] = json!("acme.example");
    server.deploy(&tenant, &configuration).await;

    let response = server
        .get("/api/v1/auth/providers?email=Alice%40ACME.example")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(response["tenant_id"], json!(tenant.id.as_str()));
    assert_eq!(response["tenant"]["name"], "Acme");
    assert_eq!(response["providers"][0]["id"], OIDC_PROVIDER);

    let fallback = server
        .get("/api/v1/auth/providers?email=alice%40globex.example")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(fallback["tenant_id"], Value::Null);
    assert_eq!(fallback["tenant"], Value::Null);
    assert!(
        fallback["providers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|provider| provider["id"] == "mattrax")
    );
}

async fn service_provider(server: &TestServer) -> SpDescriptor {
    let xml = server
        .get("/auth/sso/metadata")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .text();
    SpDescriptor::from_metadata_xml(xml.as_bytes()).expect("service provider metadata")
}

async fn tenant_with_saml(server: &TestServer, idp: &SamlIdp) -> (TenantId, Email, Email) {
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let providers = json!([{
        "id": SAML_PROVIDER,
        "name": "Acme SAML",
        "saml": { "metadata": idp.metadata_xml() },
    }]);
    let grants =
        json!([{ "provider": SAML_PROVIDER, "email": alice.as_str(), "role": "helpdesk" }]);
    server
        .activate_config(
            &tenant.id,
            &config(&tenant.id, &tenant.owner, providers, grants),
        )
        .await;
    (tenant.id, tenant.owner, alice)
}

async fn saml_sign_in(
    server: &TestServer,
    idp: &SamlIdp,
    tenant: &TenantId,
    email: &Email,
) -> TestResponse {
    let started = start(server, SAML_PROVIDER, tenant).await;
    let binding = started.cookie(SIGNIN_COOKIE).expect("binding cookie");
    let redirect = url::Url::parse(started.header("location").unwrap()).unwrap();
    let sp = service_provider(server).await;
    let answer = idp.answer(&sp, &redirect, email.as_str());
    server
        .post(ACS)
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .form(&[
            ("SAMLResponse", answer.response.as_str()),
            ("RelayState", answer.relay_state.as_str()),
        ])
        .send()
        .await
}

#[tokio::test]
async fn a_tenant_saml_sign_in_is_recorded_in_the_tenant() {
    let server = TestServer::builder().build().await;
    let idp = SamlIdp::start();
    let (tenant, _, alice) = tenant_with_saml(&server, &idp).await;

    saml_sign_in(&server, &idp, &tenant, &alice)
        .await
        .assert_status(StatusCode::SEE_OTHER);

    let signed_in = events(&server, &tenant, AuditKind::AuthSignedIn).await;
    assert_eq!(signed_in.len(), 1);
    assert_eq!(subject(&signed_in[0]), alice.as_str());
    assert!(matches!(
        &signed_in[0].data,
        AuditData::AuthSignedIn { provider } if provider == SAML_PROVIDER
    ));
}

#[tokio::test]
async fn a_tenant_saml_identity_the_tenant_refuses_is_recorded_as_a_failed_sign_in() {
    let server = TestServer::builder().build().await;
    let idp = SamlIdp::start();
    let (tenant, _, _) = tenant_with_saml(&server, &idp).await;
    let mallory = unique_email("mallory");

    saml_sign_in(&server, &idp, &tenant, &mallory)
        .await
        .assert_error(StatusCode::FORBIDDEN, "not-granted");

    let failed = events(&server, &tenant, AuditKind::AuthSignInFailed).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(subject(&failed[0]), mallory.as_str());
    assert!(matches!(
        &failed[0].data,
        AuditData::AuthSignInFailed { provider, .. } if provider == SAML_PROVIDER
    ));
    assert!(
        events(&server, &tenant, AuditKind::AuthSignedIn)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_mattrax_sign_in_into_a_tenant_that_refuses_it_is_recorded_as_a_failed_sign_in() {
    let fake = OidcIssuer::start().await;
    let server = TestServer::builder()
        .services_url(fake.issuer())
        .build()
        .await;
    let tenant = server.tenant().await;
    let mallory = unique_email("mallory");

    let started = server
        .post("/internal/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": "mattrax", "tenant": tenant.id, "return_to": "/" }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let binding = started.cookie(SIGNIN_COOKIE).expect("binding cookie");
    let nonce = started.location_param("nonce");
    let state = started.location_param("state");
    fake.set_claims(json!({
        "aud": server.server_key_id().await,
        "sub": mallory.as_str(),
        "name": "Mallory",
    }));
    fake.set_identity(Some(&nonce), mallory.as_str(), true);
    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "not-granted");

    let failed = events(&server, &tenant.id, AuditKind::AuthSignInFailed).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(subject(&failed[0]), mallory.as_str());
    assert!(matches!(
        &failed[0].data,
        AuditData::AuthSignInFailed { provider, .. } if provider == "mattrax"
    ));
}

async fn mattrax_sign_in(
    server: &TestServer,
    fake: &OidcIssuer,
    body: Value,
    email: &Email,
) -> TestResponse {
    let started = server
        .post("/internal/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(body)
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let binding = started.cookie(SIGNIN_COOKIE).expect("binding cookie");
    let nonce = started.location_param("nonce");
    let state = started.location_param("state");
    fake.set_claims(json!({
        "aud": server.server_key_id().await,
        "sub": email.as_str(),
        "name": "Person",
    }));
    fake.set_identity(Some(&nonce), email.as_str(), true);
    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
}

#[tokio::test]
async fn a_mattrax_sign_in_into_a_tenant_is_recorded_in_the_tenant() {
    let fake = OidcIssuer::start().await;
    let server = TestServer::builder()
        .services_url(fake.issuer())
        .build()
        .await;
    let tenant = server.tenant().await;

    let finished = mattrax_sign_in(
        &server,
        &fake,
        json!({ "provider": "mattrax", "tenant": tenant.id, "return_to": "/" }),
        &tenant.owner,
    )
    .await
    .assert_status(StatusCode::SEE_OTHER);
    assert!(finished.cookie(SESSION_COOKIE).is_some());

    let signed_in = events(&server, &tenant.id, AuditKind::AuthSignedIn).await;
    assert_eq!(signed_in.len(), 1);
    assert_eq!(subject(&signed_in[0]), tenant.owner.as_str());
    assert!(matches!(signed_in[0].outcome, Outcome::Success));
    assert!(matches!(
        &signed_in[0].data,
        AuditData::AuthSignedIn { provider } if provider == "mattrax"
    ));
}

#[tokio::test]
async fn a_mattrax_sign_in_through_a_tenant_handoff_is_recorded_in_the_tenant() {
    let fake = OidcIssuer::start().await;
    let server = TestServer::builder()
        .services_url(fake.issuer())
        .build()
        .await;
    let tenant = server.tenant().await;
    let device = server
        .post("/oauth/device_authorization")
        .json(json!({ "tenant": tenant.id }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let handoff = device["device_code"]
        .as_str()
        .unwrap()
        .split_once('.')
        .unwrap()
        .0
        .to_owned();

    mattrax_sign_in(
        &server,
        &fake,
        json!({ "provider": "mattrax", "return_to": "/", "handoff": handoff }),
        &tenant.owner,
    )
    .await
    .assert_status(StatusCode::SEE_OTHER);

    let signed_in = events(&server, &tenant.id, AuditKind::AuthSignedIn).await;
    assert_eq!(signed_in.len(), 1);
    assert_eq!(subject(&signed_in[0]), tenant.owner.as_str());
    assert!(matches!(
        &signed_in[0].data,
        AuditData::AuthSignedIn { provider } if provider == "mattrax"
    ));
}

#[tokio::test]
async fn a_mattrax_sign_in_without_a_tenant_is_only_traced() {
    let fake = OidcIssuer::start().await;
    let server = TestServer::builder()
        .services_url(fake.issuer())
        .build()
        .await;
    let tenant = server.tenant().await;

    mattrax_sign_in(
        &server,
        &fake,
        json!({ "provider": "mattrax", "return_to": "/" }),
        &tenant.owner,
    )
    .await
    .assert_status(StatusCode::SEE_OTHER);

    assert!(
        events(&server, &tenant.id, AuditKind::AuthSignedIn)
            .await
            .is_empty()
    );
}
