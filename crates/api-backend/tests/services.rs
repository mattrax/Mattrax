#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The connection to Mattrax Cloud Services, driven against a fake Cloud Services
//! endpoint behind the `Egress` WebSocket seam: the handshake, `hello`, publishing
//! tenants, `set_limit`, `usage`, `authorize` and APNs signing.

use mttx_api::{Health, ServicesState, StartAppleApnsResponse, TenantView};
use mttx_domain::TenantId;
use mttx_services_sdk::{
    ApnsSignReply, Authorize, AuthorizeReply, CloudRequest, HelloReply, Narrowing, Outcome,
    ServerRequest, SetLimit, TenantLimit, Tenants, Usage, UsageReply,
};
use mttx_testkit::{
    CloudSocket, FakeCloud, StatusCode, TestResponseExt as _, TestServer, eventually,
};
use serde_json::json;

async fn connected() -> (TestServer, FakeCloud, CloudSocket) {
    let cloud = FakeCloud::new();
    let server = TestServer::builder()
        .fake_oidc()
        .cloud(&cloud)
        .build()
        .await;
    let socket = cloud.accept().await;
    (server, cloud, socket)
}

async fn hello(socket: &mut CloudSocket, reply: HelloReply) -> mttx_services_sdk::Hello {
    socket.handshake().await;
    let request = socket.request().await;
    let ServerRequest::Hello(hello) = request.request else {
        panic!("expected hello, got {:?}", request.request);
    };
    socket.respond(&request.id, Outcome::ok(&reply).unwrap());
    hello
}

fn unclaimed() -> HelloReply {
    HelloReply {
        hosted: false,
        claimed: false,
        claim_url: Some("https://mattrax.app/services/claim/abc".to_owned()),
        limits: Vec::new(),
    }
}

async fn tenants(socket: &mut CloudSocket) -> Tenants {
    let request = socket.request().await;
    let ServerRequest::Tenants(tenants) = request.request else {
        panic!("expected tenants, got {:?}", request.request);
    };
    socket.respond(
        &request.id,
        Outcome::ok(&mttx_services_sdk::Empty {}).unwrap(),
    );
    tenants
}

async fn health(server: &TestServer) -> Health {
    server
        .get("/api/v1/health")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

async fn wait_connected(server: &TestServer) -> Health {
    eventually("the connection to Cloud Services", || async {
        let health = health(server).await;
        (health.services.state == ServicesState::Connected).then_some(health)
    })
    .await
}

#[tokio::test]
async fn the_server_proves_its_key_says_hello_and_publishes_every_tenant() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;

    assert!(socket.url.ends_with(mttx_services_sdk::CONNECT_PATH));
    let hello = hello(&mut socket, unclaimed()).await;
    assert_eq!(hello.origin, server.public_url());

    let published = tenants(&mut socket).await;
    let entry = published
        .tenants
        .iter()
        .find(|published| published.id == tenant.id)
        .expect("the tenant is published");
    assert!(!entry.deleted);
    assert_eq!(entry.access.len(), 1);
    assert_eq!(
        entry.access[0].narrowing,
        Narrowing::Email(tenant.owner.as_str().to_ascii_lowercase())
    );
    assert!(
        entry.access[0]
            .permissions
            .contains(&"billing:manage".to_owned())
    );

    let health = wait_connected(&server).await;
    assert_eq!(health.services.key_id, socket.key_id);
    assert!(!health.services.claimed);
    assert!(!health.services.hosted);
}

#[tokio::test]
async fn the_key_survives_reconnects() {
    let (server, cloud, mut socket) = connected().await;
    let first = socket.handshake().await;
    drop(socket);

    let mut socket = cloud.accept().await;
    assert_eq!(socket.handshake().await, first);
    assert_eq!(
        health(&server).await.services.key_id.as_deref(),
        Some(first.as_str())
    );
}

#[tokio::test]
async fn deleting_a_tenant_publishes_it_as_deleted() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;
    hello(&mut socket, unclaimed()).await;
    tenants(&mut socket).await;

    server
        .delete_as(format!("/api/v1/tenants/{}", tenant.id), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    let published = tenants(&mut socket).await;
    let entry = published
        .tenants
        .iter()
        .find(|published| published.id == tenant.id)
        .unwrap();
    assert!(entry.deleted);
}

async fn view(server: &TestServer, tenant: &mttx_testkit::TestTenant) -> TenantView {
    server
        .get_as(format!("/api/v1/tenants/{}", tenant.id), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json::<TenantView>()
}

async fn set_limit(socket: &mut CloudSocket, tenant: &TenantId, limit: Option<u32>, version: u64) {
    let outcome = socket
        .call(CloudRequest::SetLimit(SetLimit {
            tenant_id: tenant.clone(),
            limit,
            version,
        }))
        .await;
    assert!(matches!(outcome, Outcome::Ok(_)), "{outcome:?}");
}

#[tokio::test]
async fn a_hosted_server_keeps_only_newer_limits_and_leaves_unlisted_tenants_alone() {
    let (server, _cloud, mut socket) = connected().await;
    let limited = server.tenant().await;
    let other = server.tenant_named("Other").await;
    server
        .depot()
        .tenant_enrollment_limits_set(&[(other.id.clone(), Some(3), 2)])
        .await
        .unwrap();

    hello(
        &mut socket,
        HelloReply {
            hosted: true,
            claimed: false,
            claim_url: None,
            limits: vec![TenantLimit {
                tenant_id: limited.id.clone(),
                limit: Some(5),
                version: 4,
            }],
        },
    )
    .await;
    tenants(&mut socket).await;
    wait_connected(&server).await;

    let seen = view(&server, &limited).await;
    assert_eq!(seen.services.enrollment_limit, Some(5));
    assert_eq!(seen.services.state, ServicesState::Connected);
    assert_eq!(
        view(&server, &other).await.services.enrollment_limit,
        Some(3)
    );

    set_limit(&mut socket, &limited.id, None, 3).await;
    assert_eq!(
        view(&server, &limited).await.services.enrollment_limit,
        Some(5)
    );
    set_limit(&mut socket, &limited.id, None, 5).await;
    assert_eq!(
        view(&server, &limited).await.services.enrollment_limit,
        None
    );
    set_limit(&mut socket, &limited.id, Some(2), 5).await;
    assert_eq!(
        view(&server, &limited).await.services.enrollment_limit,
        None
    );
}

#[tokio::test]
async fn a_self_hosted_server_ignores_every_limit() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;
    hello(
        &mut socket,
        HelloReply {
            limits: vec![TenantLimit {
                tenant_id: tenant.id.clone(),
                limit: Some(1),
                version: 1,
            }],
            ..unclaimed()
        },
    )
    .await;
    tenants(&mut socket).await;
    wait_connected(&server).await;
    set_limit(&mut socket, &tenant.id, Some(1), 2).await;
    assert_eq!(view(&server, &tenant).await.services.enrollment_limit, None);
}

#[tokio::test]
async fn usage_reports_every_active_tenant() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;
    hello(&mut socket, unclaimed()).await;
    tenants(&mut socket).await;

    let Outcome::Ok(body) = socket.call(CloudRequest::Usage(Usage {})).await else {
        panic!("usage failed");
    };
    let usage: UsageReply = serde_json::from_value(body).unwrap();
    let entry = usage
        .tenants
        .iter()
        .find(|usage| usage.tenant_id == tenant.id)
        .unwrap();
    assert_eq!(entry.active_devices, 0);
}

async fn authorize(socket: &mut CloudSocket, request: Authorize) -> bool {
    let Outcome::Ok(body) = socket.call(CloudRequest::Authorize(request)).await else {
        panic!("authorize failed");
    };
    serde_json::from_value::<AuthorizeReply>(body)
        .unwrap()
        .allowed
}

#[tokio::test]
async fn authorize_answers_from_the_tenants_access_and_never_allows_a_bad_token() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;
    hello(&mut socket, unclaimed()).await;
    tenants(&mut socket).await;
    let idp = server.mattrax_idp();
    let owner = tenant.owner.as_str();
    let request = |id_token: String| Authorize {
        id_token,
        tenant_id: tenant.id.clone(),
        permission: "billing:manage".to_owned(),
        action: "subscribe".to_owned(),
    };

    assert!(
        authorize(
            &mut socket,
            request(idp.authorize_token(server.public_url(), "acct-1", owner))
        )
        .await
    );
    let refused = [
        idp.id_token(server.public_url(), "acct-1", owner),
        idp.authorize_token(server.public_url(), "acct-2", "someone@else.test"),
        idp.authorize_token("https://another.example.test", "acct-1", owner),
        idp.services_grant(
            server.public_url(),
            &server.server_key_id().await,
            &tenant.id,
            "acct-1",
            owner,
        ),
        idp.sign_es256(
            mttx_services_sdk::AUTHORIZE_TOKEN_TYPE,
            &json!({"iss": "https://evil.test", "aud": server.public_url(), "sub": "acct-1", "email": owner, "email_verified": true, "iat": 0, "exp": 4_000_000_000_i64}),
        ),
        "not a token".to_owned(),
    ];
    for id_token in refused {
        assert!(!authorize(&mut socket, request(id_token)).await);
    }
    assert!(
        !authorize(
            &mut socket,
            Authorize {
                permission: "no-such:permission".to_owned(),
                ..request(idp.authorize_token(server.public_url(), "acct-1", owner))
            }
        )
        .await
    );
}

#[tokio::test]
async fn apns_requests_are_signed_over_the_connection() {
    let cloud = FakeCloud::new();
    let server = TestServer::builder().cloud(&cloud).build().await;
    let apple = server.apple_tenant().await;
    let mut socket = cloud.accept().await;
    hello(&mut socket, unclaimed()).await;
    tenants(&mut socket).await;
    wait_connected(&server).await;

    let path = format!("/api/v1/tenants/{}/apple/apns/requests", apple.id());
    let pending = server
        .post_as(path.clone(), apple.token())
        .json(json!({"apple_id": "it@example.test"}))
        .send();
    let answer = async {
        let request = socket.request().await;
        let ServerRequest::ApnsSign(sign) = &request.request else {
            panic!("expected apns_sign, got {:?}", request.request);
        };
        assert_eq!(&sign.tenant_id, apple.id());
        socket.respond(
            &request.id,
            Outcome::ok(&ApnsSignReply {
                plist: "<plist/>".to_owned(),
            })
            .unwrap(),
        );
    };
    let (response, ()) = tokio::join!(pending, answer);
    let started: StartAppleApnsResponse = response.assert_status(StatusCode::CREATED).json();
    assert_eq!(started.plist, "PHBsaXN0Lz4=");

    let pending = server
        .post_as(path, apple.token())
        .json(json!({"apple_id": "it@example.test"}))
        .send();
    let answer = async {
        let request = socket.request().await;
        socket.respond(&request.id, Outcome::error("billing-required", "subscribe"));
    };
    let (response, ()) = tokio::join!(pending, answer);
    response.assert_error(StatusCode::SERVICE_UNAVAILABLE, "services-unavailable");
}

#[tokio::test]
async fn health_reports_services_off() {
    let server = TestServer::builder().services_off().build().await;
    let health = health(&server).await;
    assert_eq!(health.services.state, ServicesState::Off);
    assert_eq!(health.services.key_id, None);
}
