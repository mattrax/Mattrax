#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The connection to Mattrax Cloud Services, driven against a fake Cloud Services
//! endpoint behind the `Egress` WebSocket seam: the handshake, `hello`, `access`,
//! `signed_in`, `purged`, `limits`, `usage` and APNs signing.

use mttx_api::{Health, ServicesState, StartAppleApnsResponse, TenantView};
use mttx_services_sdk::{
    AccessReply, AccessRequest, Account, ApnsSignReply, CloudRequest, HelloReply, Limits, Outcome,
    ServerRequest, Usage, UsageReply,
};
use mttx_testkit::{
    CloudSocket, DpopKey, FakeCloud, PUBLIC_URL, StatusCode, TestResponseExt as _, TestServer,
    eventually,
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

fn greeting() -> HelloReply {
    HelloReply {
        limits: Limits::default(),
    }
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
async fn the_server_proves_its_key_and_says_hello() {
    let (server, _cloud, mut socket) = connected().await;

    assert!(socket.url.ends_with(mttx_services_sdk::CONNECT_PATH));
    let hello = hello(&mut socket, greeting()).await;
    assert_eq!(hello.origin, server.public_url());

    let health = wait_connected(&server).await;
    assert_eq!(health.services.key_id, socket.key_id);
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

async fn access(socket: &mut CloudSocket, sub: &str, email: &str, verified: bool) -> AccessReply {
    let request = CloudRequest::Access(AccessRequest {
        account: Account {
            sub: sub.to_owned(),
            email: email.to_owned(),
            email_verified: verified,
            name: Some("Someone".to_owned()),
        },
    });
    let Outcome::Ok(body) = socket.call(request).await else {
        panic!("access failed");
    };
    serde_json::from_value(body).unwrap()
}

#[tokio::test]
async fn access_answers_from_each_live_tenants_access() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;
    let deleted = server.tenant_named("Deleted").await;
    hello(&mut socket, greeting()).await;
    server
        .delete_as(format!("/api/v1/tenants/{}", deleted.id), &deleted.token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    let owner = tenant.owner.as_str().to_ascii_uppercase();
    let answer = access(&mut socket, "acct-1", &owner, true).await;
    assert_eq!(answer.tenants.len(), 1);
    assert_eq!(answer.tenants[0].tenant_id, tenant.id);
    assert_eq!(answer.tenants[0].name, "Acme");
    assert!(
        answer.tenants[0]
            .permissions
            .contains(&"billing:manage".to_owned())
    );

    let deleted_owner = deleted.owner.as_str();
    assert!(
        access(&mut socket, "acct-2", deleted_owner, true)
            .await
            .tenants
            .is_empty()
    );
    assert!(
        access(&mut socket, "acct-1", &owner, false)
            .await
            .tenants
            .is_empty()
    );
    assert!(
        access(&mut socket, "acct-3", "someone@else.test", true)
            .await
            .tenants
            .is_empty()
    );
}

#[tokio::test]
async fn an_exchanged_mattrax_id_token_is_forwarded() {
    let (server, _cloud, mut socket) = connected().await;
    hello(&mut socket, greeting()).await;
    wait_connected(&server).await;

    let id_token = server
        .mattrax_idp()
        .id_token(PUBLIC_URL, "acct-1", "it@example.test");
    let key = DpopKey::generate();
    let url = format!("{PUBLIC_URL}/oauth/token");
    let exchanged = server
        .post("/oauth/token")
        .header("dpop", key.proof("POST", &url, None))
        .form(&[
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            (
                "subject_token_type",
                "urn:ietf:params:oauth:token-type:id_token",
            ),
            ("subject_token", id_token.as_str()),
        ])
        .send();
    let (response, request) = tokio::join!(exchanged, socket.request());
    response.assert_status(StatusCode::OK);
    let ServerRequest::SignedIn(signed_in) = request.request else {
        panic!("expected signed_in, got {:?}", request.request);
    };
    assert_eq!(signed_in.id_token, id_token);
    socket.respond(
        &request.id,
        Outcome::ok(&mttx_services_sdk::Empty {}).unwrap(),
    );
}

#[tokio::test]
async fn purging_a_tenant_tells_cloud_services() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;
    hello(&mut socket, greeting()).await;
    wait_connected(&server).await;
    server
        .delete_as(format!("/api/v1/tenants/{}", tenant.id), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    let later = mttx_testkit::now().add_days(31);
    mttx_api_backend::purge::purge_due(&server.state, later).await;
    let request = socket.request().await;
    let ServerRequest::Purged(purged) = request.request else {
        panic!("expected purged, got {:?}", request.request);
    };
    assert_eq!(purged.tenant_id, tenant.id);
}

async fn view(server: &TestServer, tenant: &mttx_testkit::TestTenant) -> TenantView {
    server
        .get_as(format!("/api/v1/tenants/{}", tenant.id), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json::<TenantView>()
}

async fn push(socket: &mut CloudSocket, limits: Limits) {
    let outcome = socket.call(CloudRequest::Limits(limits)).await;
    assert!(matches!(outcome, Outcome::Ok(_)), "{outcome:?}");
}

#[tokio::test]
async fn the_server_keeps_only_the_newest_limits_and_exempt_tenants_have_none() {
    let (server, _cloud, mut socket) = connected().await;
    let limited = server.tenant().await;
    let exempt = server.tenant_named("Exempt").await;

    hello(
        &mut socket,
        HelloReply {
            limits: Limits {
                version: 4,
                limit: Some(5),
                exempt: vec![exempt.id.clone()],
            },
        },
    )
    .await;
    wait_connected(&server).await;

    assert_eq!(
        view(&server, &limited).await.services.enrollment_limit,
        Some(5)
    );
    assert_eq!(view(&server, &exempt).await.services.enrollment_limit, None);

    push(
        &mut socket,
        Limits {
            version: 3,
            limit: None,
            exempt: Vec::new(),
        },
    )
    .await;
    assert_eq!(
        view(&server, &limited).await.services.enrollment_limit,
        Some(5)
    );
    push(
        &mut socket,
        Limits {
            version: 5,
            limit: Some(2),
            exempt: Vec::new(),
        },
    )
    .await;
    assert_eq!(
        view(&server, &limited).await.services.enrollment_limit,
        Some(2)
    );
    assert_eq!(
        view(&server, &exempt).await.services.enrollment_limit,
        Some(2)
    );
    push(
        &mut socket,
        Limits {
            version: 5,
            limit: None,
            exempt: Vec::new(),
        },
    )
    .await;
    assert_eq!(
        view(&server, &limited).await.services.enrollment_limit,
        Some(2)
    );
}

#[tokio::test]
async fn usage_reports_every_active_tenant() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;
    hello(&mut socket, greeting()).await;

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

#[tokio::test]
async fn apns_requests_are_signed_over_the_connection() {
    let cloud = FakeCloud::new();
    let server = TestServer::builder().cloud(&cloud).build().await;
    let apple = server.apple_tenant().await;
    let mut socket = cloud.accept().await;
    hello(&mut socket, greeting()).await;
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
