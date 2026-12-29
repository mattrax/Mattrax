#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The connection to Mattrax Cloud Services, driven against a fake Cloud Services
//! endpoint behind the `Egress` WebSocket seam: the signed upgrade, `hello`, `access`,
//! `usage`, `purged` and APNs signing.

use mttx_api::{Health, ServicesState, StartAppleApnsResponse, TenantView};

use mttx_services_sdk::{
    AccessReply, AccessRequest, Account, Allowance, ApnsSignReply, CloudRequest, HelloReply,
    HostedAllowance, Outcome, ServerRequest,
};
use mttx_testkit::TestClock;
use mttx_testkit::{
    CloudSocket, Credential, DpopKey, FakeCloud, StatusCode, TestResponseExt as _, TestServer,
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
    let request = socket.request().await;
    let ServerRequest::Hello(hello) = request.request else {
        panic!("expected hello, got {:?}", request.request);
    };
    socket.respond(&request.id, Outcome::ok(&reply).unwrap());
    hello
}

fn greeting() -> HelloReply {
    HelloReply {
        hosted: false,
        client_secret: "client-secret".to_owned(),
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
    assert_eq!(server.state.cloud.services.client_secret(), None);
    let hello = hello(&mut socket, greeting()).await;
    assert_eq!(hello.origin, server.public_url());

    let health = wait_connected(&server).await;
    assert_eq!(health.services.key_id, socket.key_id);
    assert_eq!(
        server.state.cloud.services.client_secret(),
        Some(greeting().client_secret)
    );
    assert_eq!(
        server.mattrax_identity(),
        mttx_config_schema::mattrax_identity(
            server.mattrax_idp().issuer(),
            socket.key_id.as_deref().unwrap()
        )
    );
}

#[tokio::test]
async fn the_key_survives_reconnects() {
    let (server, cloud, socket) = connected().await;
    let first = socket.key_id.clone().unwrap();
    drop(socket);

    let socket = cloud.accept().await;
    assert_eq!(socket.key_id.as_deref(), Some(first.as_str()));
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
async fn a_presented_mattrax_id_token_signs_in_only_with_its_bound_key() {
    let (server, _cloud, mut socket) = connected().await;
    hello(&mut socket, greeting()).await;
    wait_connected(&server).await;

    let key = DpopKey::generate();
    let secret = server.mattrax_idp().id_token(
        &server.server_key_id().await,
        "acct-1",
        "it@example.test",
        &key.thumbprint(),
    );
    let bound = Credential {
        secret: secret.clone(),
        key,
    };
    server
        .get_as("/api/v1/auth/session", &bound)
        .send()
        .await
        .assert_status(StatusCode::OK);
    let stolen = Credential {
        secret,
        key: DpopKey::generate(),
    };
    server
        .get_as("/api/v1/auth/session", &stolen)
        .send()
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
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
    mttx_api_backend::jobs::purge::purge_due(
        &server.state,
        &server.authority().background(),
        later,
    )
    .await;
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

async fn answer_usage(socket: &mut CloudSocket, tenant: &mttx_domain::TenantId, outcome: Outcome) {
    let request = socket.request().await;
    let ServerRequest::Usage(usage) = &request.request else {
        panic!("expected usage, got {:?}", request.request);
    };
    assert_eq!(&usage.tenant_id, tenant);
    assert_eq!(usage.active_devices, 0);
    socket.respond(&request.id, outcome);
}

fn hosted(allowed_devices: Option<u32>, valid_until: i64) -> Allowance {
    Allowance::Hosted(HostedAllowance {
        allowed_devices,
        free_devices: 2,
        valid_until,
    })
}

async fn store(server: &TestServer, tenant: &mttx_domain::TenantId, allowance: Allowance) {
    let stored = serde_json::to_string(&allowance).unwrap();
    assert!(
        server
            .state
            .store
            .depot
            .tenant_services_allowance_set(
                &mttx_testkit::system_grant::<mttx_authz::AllowanceRefresh>(tenant),
                &stored
            )
            .await
            .unwrap()
    );
}

async fn limit_without_asking(server: &TestServer, tenant: &mttx_domain::TenantId) -> Option<u32> {
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        mttx_api_backend::jobs::services::device_limit(
            &server.state,
            &server.authority().background(),
            tenant,
            Some(9),
        ),
    )
    .await
    .expect("the server asked Cloud Services")
    .unwrap()
}

async fn limit_asking(
    server: &TestServer,
    socket: &mut CloudSocket,
    tenant: &mttx_domain::TenantId,
    outcome: Outcome,
) -> Option<u32> {
    let background = server.authority().background();
    let (limit, ()) = tokio::join!(
        mttx_api_backend::jobs::services::device_limit(&server.state, &background, tenant, Some(9)),
        answer_usage(socket, tenant, outcome)
    );
    limit.unwrap()
}

#[tokio::test]
async fn a_hosted_tenant_is_held_to_its_allowance_until_it_expires() {
    let start = mttx_testkit::now().unix_timestamp();
    let clock = TestClock::at(start);
    let cloud = FakeCloud::new();
    let server = TestServer::builder()
        .fake_oidc()
        .cloud(&cloud)
        .clock(clock.clone())
        .build()
        .await;
    let mut socket = cloud.accept().await;
    let tenant = server.tenant().await;
    hello(
        &mut socket,
        HelloReply {
            hosted: true,
            ..greeting()
        },
    )
    .await;
    wait_connected(&server).await;
    assert_eq!(view(&server, &tenant).await.services.allowance, None);

    let unavailable = || Outcome::error("unavailable", "Stripe");
    assert_eq!(
        limit_asking(&server, &mut socket, &tenant.id, unavailable()).await,
        Some(0)
    );
    let free = hosted(Some(2), start + 3600);
    assert_eq!(
        limit_asking(
            &server,
            &mut socket,
            &tenant.id,
            Outcome::ok(&free).unwrap()
        )
        .await,
        Some(2)
    );
    let viewed = view(&server, &tenant).await.services.allowance.unwrap();
    assert_eq!(viewed.allowed_devices, Some(2));
    assert_eq!(viewed.valid_until.unix_timestamp(), start + 3600);
    assert_eq!(limit_without_asking(&server, &tenant.id).await, Some(2));

    store(&server, &tenant.id, hosted(Some(0), start + 3600)).await;
    assert_eq!(
        limit_asking(&server, &mut socket, &tenant.id, unavailable()).await,
        Some(0)
    );
    let subscribed = hosted(None, start + 60);
    assert_eq!(
        limit_asking(
            &server,
            &mut socket,
            &tenant.id,
            Outcome::ok(&subscribed).unwrap()
        )
        .await,
        Some(9)
    );
    assert_eq!(limit_without_asking(&server, &tenant.id).await, Some(9));

    clock.advance(60);
    assert_eq!(
        limit_asking(&server, &mut socket, &tenant.id, unavailable()).await,
        Some(2)
    );
    assert_eq!(
        limit_asking(
            &server,
            &mut socket,
            &tenant.id,
            Outcome::ok(&json!({ "later": 1 })).unwrap()
        )
        .await,
        Some(9)
    );
    assert_eq!(view(&server, &tenant).await.services.allowance, None);
}

#[tokio::test]
async fn a_self_hosted_server_without_an_allowance_never_asks() {
    let (server, _cloud, mut socket) = connected().await;
    let tenant = server.tenant().await;
    hello(&mut socket, greeting()).await;
    wait_connected(&server).await;
    assert_eq!(limit_without_asking(&server, &tenant.id).await, Some(9));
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
